use std::collections::BTreeSet;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Painter, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, pos2, vec2,
};

use super::automation::lane_editor;
use super::fades::{self, Handle};
use super::gain_drag::GainDrag;
use super::slip_drag::SlipDrag;
use super::axis::{self, TimeAxis};
use super::cursor::Grip;
use super::{theme, widgets};
use crate::bounce::Bounce;
use crate::model::{Clip, ClipContent, ClipKind, ParamTarget, Project, Uid};
use crate::multiplayer::{On, Spot};
use crate::session::{BankDrag, ClipDrag, FileDrag, Focus, Session, TimeSelection, Tool, TrackDrag};

struct TrackDrop {
    before: Option<Uid>,
    parent: Option<Uid>,
    highlight: Option<Rect>,
    line: f32,
}
use crate::media_cache::MediaCache;
use crate::keymap::{self, Action};

const HEADER_W: f32 = 210.0;
const RULER_H: f32 = 26.0;
const MAP_H: f32 = 34.0;
/// What keeps the returns apart from the tracks above them.
const RETURNS_GAP: f32 = 8.0;
const LANE_H: f32 = 52.0;
/// How wide and high a clip is at least for the handles of its fades to show in it, and how far from its
/// ends they stay: clear of where these are taken hold of.
const FADE_ROOM: egui::Vec2 = vec2(48.0, 34.0);
const FADE_INSET: f32 = 12.0;
const CLIP_HEADER: f32 = 14.0;

#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Body,
    Left,
    Right,
}

enum Drag {
    None,
    Move {
        anchor_beat: f64,
        anchor_track: usize,
        primary: Uid,
        items: Vec<(Uid, usize, f64)>,
        /// Copies left where the clips were, when it is copies that are dragged.
        copies: Vec<Uid>,
    },
    Resize {
        clip: Uid,
        edge: Edge,
        start: f64,
        length: f64,
        offset: f64,
        looping: bool,
        /// The loop it had.
        region: Option<(f64, f64)>,
    },
    Gain(GainDrag),
    /// Fades at the ends of clips, all by as much: whose handle is held, how far from where its fade
    /// ends the pointer took it, and each with how long it faded there.
    Fade { clip: Uid, handle: Handle, grab: f32, of: Vec<(Uid, f64)> },
    Slip(SlipDrag),
    /// Stretching a clip from its end: the clip as it was, to stretch anew each frame.
    Stretch {
        base: Box<Clip>,
    },
    Marquee {
        origin: Pos2,
        base: BTreeSet<Uid>,
    },
    Seek,
    Loop {
        anchor: f64,
    },
    Time {
        anchor: f64,
        anchor_y: f32,
        /// Begun on an automation lane: the selection takes lanes, not clips.
        lanes: bool,
    },
    Erase,
}

#[derive(Clone, Copy)]
enum ContextTarget {
    Clip(Uid),
    Empty { track: Option<usize>, beat: f64 },
}

#[derive(Clone, Copy)]
enum Row {
    Track { index: usize, rect: Rect },
    /// A return's, at `index` among the tracks, or (none) the master's under them, at the bottom:
    /// they hold no clips, only their lanes under them.
    Bus { index: Option<usize>, rect: Rect },
    /// Lane `lane` of track `track`, at `index` among the tracks (none for a return's and the
    /// master's lanes).
    Lane { track: Uid, index: Option<usize>, lane: usize, rect: Rect },
}

impl Row {
    fn rect(&self) -> Rect {
        match self {
            Row::Track { rect, .. } | Row::Bus { rect, .. } | Row::Lane { rect, .. } => *rect,
        }
    }

    /// Where among the tracks the track of the row is that clips go on, or a group of such; none for
    /// a return's rows and the master's.
    fn track(&self) -> Option<usize> {
        match self {
            Row::Track { index, .. } => Some(*index),
            Row::Bus { .. } => None,
            Row::Lane { index, .. } => *index,
        }
    }

    /// The track the row is of, a return and the master too.
    fn id(&self, project: &Project) -> Uid {
        match self {
            Row::Track { index, .. } => project.tracks[*index].id,
            Row::Bus { index, .. } => index.map_or(project.master.id, |i| project.tracks[i].id),
            Row::Lane { track, .. } => *track,
        }
    }
}

pub struct Arranger {
    pub axis: TimeAxis,
    scroll_y: f32,
    drag: Drag,
    context: Option<ContextTarget>,
    pub content_rect: Rect,
    new_track_hint: bool,
    sections: super::sections::Strip,
    vzoom: f32,
    panning: bool,
    map_grab: Option<(f64, f32)>,
    /// Mirrors Session::show_automation for the layout helpers that only see the project.
    lanes_shown: bool,
    /// Whether it was in sight since its shortcuts were last listened to.
    shown: bool,
}

impl Default for Arranger {
    fn default() -> Self {
        Self {
            axis: TimeAxis::new(28.0),
            scroll_y: 0.0,
            drag: Drag::None,
            context: None,
            content_rect: Rect::NOTHING,
            new_track_hint: false,
            sections: Default::default(),
            vzoom: 1.0,
            panning: false,
            map_grab: None,
            lanes_shown: true,
            shown: false,
        }
    }
}

const INDENT: f32 = 12.0;

/// What adding a return does, where that is offered.
pub const ADD_RETURN: &str = "Add a return: a track for effects that others send to, as a reverb for all of them";

pub enum GroupAction {
    AddReturn,
    Group(Vec<Uid>),
    Ungroup(Uid),
    AddInside(Uid),
    /// A track beside another: below it, or above.
    AddBeside(Uid, bool),
    Move(Uid, Option<Uid>),
    Shift(Uid, bool),
    Delete(Uid),
}

pub fn apply_group_action(project: &mut Project, session: &mut Session, action: GroupAction) {
    let returned = |id: Uid| project.track(id).is_some_and(|t| t.is_return);
    match action {
        GroupAction::AddReturn => {
            session.selection.track = Some(project.add_return(None));
            session.action_label = Some("Add Return".into());
        }
        GroupAction::Group(ids) => {
            if let Some(group) = project.group_tracks(&ids) {
                session.selection.track = Some(group);
                session.action_label = Some("Group Tracks".into());
            }
        }
        GroupAction::Ungroup(id) => {
            project.ungroup(id);
            session.action_label = Some("Ungroup".into());
        }
        GroupAction::AddInside(group) => {
            let id = project.add_track_in("Track", Some(group));
            session.selection.track = Some(id);
        }
        GroupAction::AddBeside(id, below) => {
            if let Some(added) = project.add_track_beside(id, below) {
                session.selection.tracks.clear();
                session.selection.track = Some(added);
                session.action_label = Some("Add Track".into());
            }
        }
        GroupAction::Move(id, group) => {
            if project.move_into(id, group) {
                session.action_label = Some("Move to Group".into());
            }
        }
        GroupAction::Shift(id, up) => {
            let label = if returned(id) { "Move Return" } else { "Move Track" };
            if project.shift_track(id, up) {
                session.action_label = Some(label.into());
            }
        }
        GroupAction::Delete(id) => {
            session.action_label = Some(if returned(id) { "Delete Return" } else { "Delete Track" }.into());
            project.remove_track(id);
        }
    }
    session.selection.prune(project);
}

/// What there is to do with the return `id` in its menus, `moves` saying which way it goes there.
pub fn return_items(ui: &mut Ui, id: Uid, moves: [&str; 2], action: &mut Option<GroupAction>) {
    for (text, up) in moves.into_iter().zip([true, false]) {
        if widgets::menu_item(ui, text).clicked() {
            *action = Some(GroupAction::Shift(id, up));
            ui.close();
        }
    }
    if widgets::menu_item(ui, "Delete Return").on_hover_text("With what is sent to it from every track").clicked() {
        *action = Some(GroupAction::Delete(id));
        ui.close();
    }
}

/// The buttons at the end of a header, `rect`: the track's automation lanes, whether it is armed,
/// soloed, muted or inverted. The master, which isn't `mixed` with others, has only the first.
fn header_chips(ui: &mut Ui, area: Rect, visible: Rect, rect: Rect, track: &mut crate::model::Track, mixed: bool) {
    let chips = Rect::from_min_size(pos2(rect.right() - 113.0, rect.top() + 4.0), vec2(109.0, 18.0));
    if !chips.intersects(area) {
        return;
    }
    let mut child = ui.new_child(UiBuilder::new().max_rect(chips).layout(egui::Layout::right_to_left(egui::Align::Center)));
    child.set_clip_rect(visible);
    child.spacing_mut().item_spacing.x = 3.0;
    widgets::name(&child, chips.intersect(visible), &track.name);
    let was = track.automation_open;
    widgets::chip(&mut child, &mut track.automation_open, "A", theme::accent()).on_hover_text(format!("Automation lanes ({}: every track's)", keymap::text(Action::ExpandAutomation)));
    if track.automation_open && !was && track.automation.is_empty() {
        track.ensure_lane(ParamTarget::Volume);
    }
    if !mixed {
        return;
    }
    if track.takes_clips() {
        widgets::chip(&mut child, &mut track.arm, "R", theme::arm()).on_hover_text("Record arm");
    }
    widgets::chip(&mut child, &mut track.solo, "S", theme::solo()).on_hover_text("Solo");
    widgets::chip(&mut child, &mut track.mute, "M", theme::mute()).on_hover_text("Mute");
    widgets::chip(&mut child, &mut track.invert, "Ø", theme::accent()).on_hover_text("Invert phase: the track's output turned upside down");
}

/// Shows a lane of what a track's header sets: its volume, its pan, and what it sends.
fn automation_items(ui: &mut Ui, track: &mut crate::model::Track, session: &mut Session) {
    let sends: Vec<(Uid, String)> = track.sends.iter().map(|s| (s.to, s.amount.name.clone())).collect();
    let mut open = |ui: &mut Ui, target: ParamTarget| {
        let lane = track.ensure_lane(target);
        track.automation_open = true;
        session.open_lane(track.id, lane, Some(crate::ui::layout::View::Arranger));
        ui.close();
    };
    for (label, target) in [("Show Volume Automation", ParamTarget::Volume), ("Show Pan Automation", ParamTarget::Pan)] {
        if widgets::menu_item(ui, label).clicked() {
            open(ui, target);
        }
    }
    if !sends.is_empty() {
        widgets::submenu(ui, "Show Send Automation", |ui| {
            for (to, name) in &sends {
                if widgets::menu_item(ui, name).clicked() {
                    open(ui, ParamTarget::Send(*to));
                }
            }
        });
    }
}

fn ancestry(project: &Project, index: usize) -> Vec<Color32> {
    let depth = project.depth(index);
    let mut colors = Vec::new();
    let mut at = project.tracks[index].parent;
    while let Some(id) = at {
        let Some(t) = project.track(id) else { break };
        colors.push(t.color);
        at = t.parent;
        if colors.len() > depth {
            break;
        }
    }
    colors
}

fn focus_clip(project: &Project, session: &mut Session, id: Uid) {
    session.open_clip(project, id, Some(crate::ui::layout::View::Arranger));
}

fn clip_rect(axis: &TimeAxis, row: Rect, clip: &Clip) -> Rect {
    Rect::from_min_max(
        pos2(axis.line(clip.start), row.top()),
        pos2(axis.line(clip.end()), row.bottom()),
    )
}

pub struct Filmstrip<'a> {
    pub frames: &'a [egui::TextureId],
    pub interval: f64,
    pub aspect: f32,
    pub seconds_per_beat: f64,
}

pub struct Waveform<'a> {
    /// The files it plays, read: its own (take 0) and its takes', by take.
    pub buffers: &'a [(u32, std::sync::Arc<crate::audio_data::AudioBuffer>)],
    pub seconds_per_beat: f64,
}

/// How a clip's file is timed, warped or stretched, in its top right corner.
fn timing_label(painter: &Painter, content: Rect, media: &crate::model::MediaRef, ink: Color32) {
    if let Some(label) = media.timing_label() {
        painter.text(pos2(content.right() - 4.0, content.top() + 2.0), Align2::RIGHT_TOP, label, FontId::proportional(9.5), ink);
    }
}

/// An animation clip's frames where each shows, from `from` to `to` of its content (`x_of` placing
/// a beat of the content): a mark, and its strokes drawn small in the room the frame has before the
/// next. A warped or sliced drawing's frames show where the warp and slices put them.
pub(super) fn paint_frames(painter: &egui::Painter, content: Rect, drawing: &crate::model::Drawing, (from, to): (f64, f64), x_of: &dyn Fn(f64) -> f32, ink: Color32) {
    let visible = painter.clip_rect();
    let box_h = content.height() - 4.0;
    let box_w = box_h * crate::model::FRAME_ASPECT;
    let changes = drawing.changes(from, to);
    for (k, &(at, frame)) in changes.iter().enumerate() {
        let Some(i) = frame else { continue };
        let frame = &drawing.frames[i];
        let x = x_of(at);
        let next = x_of(changes.get(k + 1).map_or(to, |c| c.0.min(to)));
        if frame.tween && changes.get(k + 1).is_some_and(|c| c.1 == Some(i + 1)) {
            // A tween: an arrow along the bottom to the next frame.
            let (y, end) = (content.bottom() - 3.0, next - 2.0);
            painter.line_segment([pos2(x + 2.0, y), pos2(end, y)], Stroke::new(1.0_f32, ink.gamma_multiply(0.7)));
            painter.line_segment([pos2(end - 4.0, y - 3.0), pos2(end, y)], Stroke::new(1.0_f32, ink.gamma_multiply(0.7)));
        }
        let room = (next - x - 2.0).min(box_w);
        if x > visible.right() || x + room < visible.left() {
            continue;
        }
        painter.vline(x, content.y_range(), Stroke::new(1.0_f32, ink.gamma_multiply(0.6)));
        if room < 6.0 {
            continue;
        }
        let frame_box = Rect::from_min_size(pos2(x + 2.0, content.top() + 2.0), vec2(box_w, box_h));
        let shown = painter.with_clip_rect(Rect::from_min_size(frame_box.min, vec2(room, box_h)).intersect(visible));
        // Eraser strokes take away only on the GPU; small, they are left out.
        for stroke in frame.strokes.iter().filter(|s| !s.erase) {
            let color = Color32::from_rgba_unmultiplied(stroke.color[0], stroke.color[1], stroke.color[2], stroke.color[3]);
            let width = (stroke.size / 1080.0 * box_h).max(1.0);
            let points: Vec<egui::Pos2> = stroke.points.iter().map(|p| frame_box.min + vec2(p[0] * box_w, p[1] * box_h)).collect();
            shown.add(egui::Shape::line(points, Stroke::new(width, color)));
        }
    }
}

/// A clip in the arranger: its notes or wave where they are heard, through the axis's swing when
/// the clip is on the grid.
#[allow(clippy::too_many_arguments)]
pub fn paint_clip(painter: &Painter, rect: Rect, clip: &Clip, color: Color32, axis: &TimeAxis, selected: bool, film: Option<Filmstrip>, wave: Option<Waveform>, opacity: f32) {
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(rect));
    let body = theme::clip_body(color, selected, clip.muted, opacity);
    painter.rect_filled(rect, 0.0, body);
    let head = Rect::from_min_max(
        rect.min,
        pos2(rect.right(), (rect.top() + CLIP_HEADER).min(rect.bottom())),
    );
    let head_color = if clip.muted {
        color.gamma_multiply(0.4)
    } else {
        color
    };
    painter.rect_filled(head, 0.0, head_color);
    let label = match &clip.content {
        crate::model::ClipContent::Midi(m) if m.takes.len() > 1 => format!("{} · {} takes", clip.name, m.takes.len()),
        crate::model::ClipContent::Midi(_) => clip.name.clone(),
        _ => format!("{} · {}", clip.kind().label(), clip.name),
    };
    let label = if clip.link.is_some() { format!("🔗 {label}") } else { label };
    painter.with_clip_rect(head.intersect(painter.clip_rect())).text(
        pos2(head.left() + 4.0, head.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(10.5),
        theme::contrast_text(head_color),
    );
    let content = Rect::from_min_max(pos2(rect.left(), head.bottom()), rect.max).shrink2(vec2(0.0, 2.0));
    paint_body(&painter, content, clip, color, body, axis, film, wave, true);
    if clip.active_loop().is_some() {
        let mark = theme::contrast_text(head_color);
        for piece in clip.pieces().iter().skip(1) {
            let x = axis.line(piece.start) + 0.5;
            if x > rect.right() - 2.0 {
                continue;
            }
            painter.line_segment([pos2(x, head.bottom()), pos2(x, rect.bottom() - 1.0)], Stroke::new(1.0_f32, Color32::from_black_alpha(110)));
            // Each pass begins under a small rounded notch hanging from the header's top.
            let notch: Vec<Pos2> = (0..=8).map(|i| {
                let a = i as f32 / 8.0 * std::f32::consts::PI;
                pos2(x + 2.5 * a.cos(), head.top() + 2.5 * a.sin())
            }).collect();
            painter.add(egui::Shape::convex_polygon(notch, mark.gamma_multiply(0.7), Stroke::NONE));
        }
        if head.width() > 40.0 {
            let c = pos2(head.right() - 8.0, head.center().y);
            let arc: Vec<Pos2> = (0..=12).map(|i| {
                let a = -0.5 + i as f32 / 12.0 * 4.9;
                c + vec2(a.cos(), a.sin()) * 3.2
            }).collect();
            painter.add(egui::Shape::line(arc, Stroke::new(1.2_f32, mark)));
        }
    }
    let edge = rect.left() + 0.5;
    painter.line_segment([pos2(edge, rect.top()), pos2(edge, rect.bottom())], Stroke::new(1.0_f32, Color32::from_black_alpha(70)));
    if selected {
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, theme::select()), StrokeKind::Inside);
    }
}

/// What a clip plays drawn in `content`, the part of it under its header (or all of a small
/// picture of it): its notes, wave, frames or drawings, through its slices and fades, and, when
/// `labelled`, what file it plays and how it is timed.
#[allow(clippy::too_many_arguments)]
fn paint_body(painter: &Painter, content: Rect, clip: &Clip, color: Color32, body: Color32, axis: &TimeAxis, film: Option<Filmstrip>, wave: Option<Waveform>, labelled: bool) {
    let grid = axis.for_clip(clip);
    if content.height() > 4.0 {
        let ink = Color32::from_rgb(
            (color.r() as u16 * 3 / 4 + 64) as u8,
            (color.g() as u16 * 3 / 4 + 64) as u8,
            (color.b() as u16 * 3 / 4 + 64) as u8,
        );
        let ink = if clip.muted { ink.gamma_multiply(0.4) } else { ink };
        match &clip.content {
            ClipContent::Midi(midi) => {
                // What the clip plays: its comp through its slices and layers, repeated by its loop.
                let pieces = clip.pieces();
                let range = pieces.iter().map(|p| (p.content, p.content + p.end - p.start)).reduce(|x, y| (x.0.min(y.0), x.1.max(y.1))).unwrap_or((0.0, 0.0));
                let played = midi.played(range.0, range.1);
                let lo = played.iter().map(|n| n.pitch).min().unwrap_or(60);
                let hi = played.iter().map(|n| n.pitch).max().unwrap_or(60);
                let span = (hi - lo).max(11) as f32 + 1.0;
                let note_h = (content.height() / span).clamp(1.0, 6.0);
                let visible = painter.clip_rect();
                for piece in pieces {
                    if axis.x(piece.end) < visible.left() || axis.x(piece.start) > visible.right() {
                        continue;
                    }
                    let span_beats = piece.end - piece.start;
                    for note in &played {
                        let s = note.start - piece.content;
                        let e = (s + note.length).min(span_beats);
                        if e <= 0.0 || s >= span_beats {
                            continue;
                        }
                        let x0 = grid.x_written(piece.start + s.max(0.0));
                        let x1 = grid.x_written(piece.start + e).max(x0 + 1.0);
                        let frac = (note.pitch - lo) as f32 / span;
                        let y = content.bottom() - frac * content.height() - note_h;
                        painter.rect_filled(Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, note_h)), 0.0, ink);
                    }
                }
            }
            ClipContent::Audio(media) => match wave {
                Some(w) => {
                    // As it sounds: through its slices' fades and crossfades and its own fades, each
                    // take where the comp picks it.
                    for (take, buffer) in w.buffers {
                        let rate = buffer.rate as f64;
                        let at = |x: f32| {
                            clip.sounding_at(grid.written(x), w.seconds_per_beat).into_iter().filter(|t| t.0 == *take).map(|(_, s, g)| (s * rate, g)).collect()
                        };
                        super::preview::paint_mix(painter, content, buffer, &at, ink);
                    }
                    if labelled {
                        timing_label(painter, content, media, ink);
                    }
                }
                None => {
                    painter.line_segment(
                        [
                            pos2(content.left(), content.center().y),
                            pos2(content.right(), content.center().y),
                        ],
                        Stroke::new(1.0_f32, ink.gamma_multiply(0.6)),
                    );
                    if labelled {
                        media_label(painter, content, media.path.as_deref(), ink);
                    }
                }
            },
            ClipContent::Video(media) => {
                let frame_w = (content.height() * film.as_ref().map_or(16.0 / 9.0, |f| f.aspect)).max(8.0);
                let mut x = content.left();
                let mut alt = false;
                if let Some(film) = film.as_ref().filter(|f| !f.frames.is_empty()) {
                    let visible = painter.clip_rect();
                    while x < content.right() {
                        let f = Rect::from_min_max(pos2(x, content.top() + 1.0), pos2(x + frame_w, content.bottom() - 1.0));
                        if f.right() >= visible.left()
                            && f.left() <= visible.right()
                            && let Some(source) = media.heard_at(clip.content_at(grid.written(x + frame_w * 0.5) - clip.start), film.seconds_per_beat)
                        {
                            let index = ((source / film.interval).floor().max(0.0) as usize).min(film.frames.len() - 1);
                            let shown = Rect::from_min_max(f.min, pos2(f.right().min(content.right()), f.bottom()));
                            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2((shown.width() / f.width()).clamp(0.0, 1.0), 1.0));
                            painter.image(film.frames[index], shown, uv, Color32::from_white_alpha(if clip.muted { 90 } else { 235 }));
                        }
                        x += frame_w;
                    }
                    x = content.right();
                }
                while x < content.right() {
                    let f = Rect::from_min_max(
                        pos2(x + 1.0, content.top() + 3.0),
                        pos2((x + frame_w - 1.0).min(content.right()), content.bottom() - 3.0),
                    );
                    painter.rect_filled(f, 0.0, if alt { body.gamma_multiply(0.8) } else { body.gamma_multiply(1.3) });
                    alt = !alt;
                    x += frame_w;
                }
                if labelled {
                    media_label(painter, content, media.path.as_deref(), ink);
                }
                if labelled {
                    timing_label(painter, content, media, ink);
                }
            }
            ClipContent::Animation(drawing) => {
                for piece in clip.pieces() {
                    let span = (piece.content, piece.content + piece.end - piece.start);
                    paint_frames(painter, content, drawing, span, &|c| grid.x_written(piece.start + c - piece.content), ink);
                }
                if labelled && drawing.warped() {
                    painter.text(pos2(content.right() - 4.0, content.top() + 2.0), Align2::RIGHT_TOP, "Warped", FontId::proportional(9.5), ink);
                }
            }
        }
        // Notes don't fade.
        let fades = !matches!(clip.content, ClipContent::Midi(_));
        for piece in clip.pieces() {
            let len = piece.end - piece.start;
            super::slices::paint_segments(painter, content, clip.content.slices(), piece.content, piece.content + len, &|c| axis.x(piece.start + c - piece.content), ink.gamma_multiply(0.8), fades.then(|| clip.visible_content()));
        }
        if fades {
            for piece in clip.pieces() {
                let part = Rect::from_x_y_ranges(axis.x(piece.start).max(content.left())..=axis.x(piece.end).min(content.right()), content.y_range());
                fades::paint(painter, part, clip, &|c| axis.x(piece.start + c - piece.content), ink);
            }
            fades::paint_ends(painter, content, clip, &|beat| axis.x(beat), ink);
        }
    }
}

/// What a clip shows of its file where it is drawn: a video's frames, an audio file's wave, once
/// they are read.
pub struct Looks {
    strip: Option<(Vec<egui::TextureId>, f64, f32)>,
    decoded: Vec<(u32, std::sync::Arc<crate::audio_data::AudioBuffer>)>,
    seconds_per_beat: f64,
}

impl Looks {
    pub fn of(ctx: &egui::Context, video: &mut MediaCache, clip: &Clip, seconds_per_beat: f64) -> Self {
        let (strip, decoded) = match &clip.content {
            ClipContent::Video(m) => (m.path.as_deref().and_then(|p| video.thumbnails(ctx, p)), Vec::new()),
            ClipContent::Audio(m) => (None, audio_of(video, m)),
            _ => (None, Vec::new()),
        };
        Self { strip, decoded, seconds_per_beat }
    }

    pub fn film(&self) -> Option<Filmstrip<'_>> {
        self.strip.as_ref().map(|(frames, interval, aspect)| Filmstrip { frames, interval: *interval, aspect: *aspect, seconds_per_beat: self.seconds_per_beat })
    }

    pub fn wave(&self) -> Option<Waveform<'_>> {
        (!self.decoded.is_empty()).then(|| Waveform { buffers: &self.decoded, seconds_per_beat: self.seconds_per_beat })
    }
}

/// The files an audio clip plays, as far as they are read: its own (take 0), then its takes'.
pub fn audio_of(video: &mut MediaCache, m: &crate::model::MediaRef) -> Vec<(u32, std::sync::Arc<crate::audio_data::AudioBuffer>)> {
    let own = m.path.as_deref().map(|p| (0, p));
    let takes = m.takes.iter().filter_map(|t| Some((t.id, t.path.as_deref()?)));
    own.into_iter().chain(takes).filter_map(|(take, path)| Some((take, video.audio(path)?))).collect()
}

/// A small picture of a clip filling `rect`, without its header: what it plays as the arranger
/// draws it, from its start to its end.
pub fn paint_preview(painter: &Painter, rect: Rect, clip: &Clip, color: Color32, looks: &Looks) {
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(rect));
    let body = theme::clip_body(color, false, false, 1.0);
    painter.rect_filled(rect, 0.0, body);
    let axis = TimeAxis::at(rect.left(), clip.start, rect.width() / clip.length.max(1e-6) as f32);
    paint_body(&painter, rect.shrink2(vec2(0.0, 1.0)), clip, color, body, &axis, looks.film(), looks.wave(), false);
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, color.gamma_multiply(0.8)), StrokeKind::Inside);
}

fn media_label(painter: &Painter, rect: Rect, path: Option<&std::path::Path>, color: Color32) {
    let text = path
        .and_then(|p| p.file_name())
        .map_or("No media".to_string(), |n| n.to_string_lossy().into_owned());
    painter.text(
        pos2(rect.left() + 4.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(10.0),
        color,
    );
}

impl Arranger {
    fn track_height(&self, track: &crate::model::Track) -> f32 {
        (track.height * self.vzoom).max(14.0)
    }

    /// Automation lanes under a track show when its A chip is on and lanes aren't hidden globally.
    fn shown_lanes(&self, track: &crate::model::Track) -> usize {
        if self.lanes_shown && track.automation_open { track.automation.len() } else { 0 }
    }

    fn total_height(&self, project: &Project) -> f32 {
        let tracks = project.tracks.iter().enumerate().filter(|(i, _)| !project.hidden(*i)).map(|(_, t)| t);
        let rows: f32 = tracks.chain(std::iter::once(&project.master)).map(|t| self.track_height(t) + self.shown_lanes(t) as f32 * LANE_H).sum();
        rows + if project.returns().is_empty() { 0.0 } else { RETURNS_GAP }
    }

    /// The rows of the tracks that aren't folded away, each followed by its lanes, then apart from
    /// them the returns', and the master's.
    fn rows(&self, project: &Project, content: Rect) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut y = content.top() - self.scroll_y;
        let tracks = project.tracks.iter().enumerate().filter(|(i, _)| !project.hidden(*i)).map(|(i, t)| (Some(i), t));
        for (index, track) in tracks.chain(std::iter::once((None, &project.master))) {
            let height = self.track_height(track);
            if index == Some(project.first_return()) {
                y += RETURNS_GAP;
            }
            let index = index.filter(|_| !track.is_return).ok_or(index);
            let rect = Rect::from_min_max(pos2(content.left(), y.round()), pos2(content.right(), (y + height).round()));
            rows.push(match index {
                Ok(index) => Row::Track { index, rect },
                Err(index) => Row::Bus { index, rect },
            });
            y += height;
            for lane in 0..self.shown_lanes(track) {
                let rect = Rect::from_min_size(pos2(content.left(), y), vec2(content.width(), LANE_H));
                rows.push(Row::Lane { track: track.id, index: index.ok(), lane, rect });
                y += LANE_H;
            }
        }
        rows
    }

    fn row_at(rows: &[Row], y: f32) -> Option<Row> {
        rows.iter().copied().find(|r| r.rect().y_range().contains(y))
    }

    /// The track at `y`: above the rows the first, below the tracks (on the returns' and the master's
    /// rows too) the last.
    fn track_at_clamped(rows: &[Row], y: f32) -> usize {
        if let Some(index) = Self::row_at(rows, y).and_then(|r| r.track()) {
            return index;
        }
        match rows.first() {
            Some(first) if y < first.rect().top() => 0,
            _ => rows.iter().rev().find_map(Row::track).unwrap_or(0),
        }
    }

    /// Where the tracks end and a new one would go: above the returns' and the master's rows.
    fn tracks_end(rows: &[Row], top: f32) -> f32 {
        rows.iter().rev().find(|r| r.track().is_some()).map_or(top, |r| r.rect().bottom())
    }

    /// What dragging an edge of clip `id` at `pos` does: the upper part loops; the end of an
    /// audio or video clip stretches in its middle third; the rest trims.
    /// Where the handles of the fades at `clip`'s ends show, its row being `row`: under its title, just
    /// inside of where its ends are taken hold of, so that these stay free. None where there is no
    /// room for them, or it is notes, which don't fade.
    fn fade_handles(&self, row: Rect, clip: &Clip) -> Vec<(Handle, Pos2)> {
        let r = clip_rect(&self.axis, row, clip);
        if clip.kind() == crate::model::ClipKind::Midi || r.width() < FADE_ROOM.x || r.height() < FADE_ROOM.y {
            return Vec::new();
        }
        let (fin, fout) = clip.end_fades();
        let y = r.top() + CLIP_HEADER + fades::TOP;
        let inside = |beat: f64| pos2(self.axis.x(beat).clamp(r.left() + FADE_INSET, r.right() - FADE_INSET), y);
        vec![(Handle::In, inside(clip.start + fin)), (Handle::Out, inside(clip.end() - fout))]
    }

    /// The fade handle at `pos`, of the clip there.
    fn near_fade(&self, project: &Project, rows: &[Row], pos: Pos2) -> Option<(Uid, Handle)> {
        let Some(Row::Track { rect, .. }) = Self::row_at(rows, pos.y) else { return None };
        let (id, edge) = self.hit_clip(project, rows, pos)?;
        let handles = self.fade_handles(rect, project.clip(id).filter(|_| edge == Edge::Body)?);
        let reached = handles.into_iter().filter_map(|(h, p)| Some((h, h.reach(p, pos)?)));
        reached.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(h, _)| (id, h))
    }

    fn grip(&self, project: &Project, rows: &[Row], id: Uid, edge: Edge, pos: Pos2) -> Grip {
        let Some(row) = rows.iter().find_map(|r| match r {
            Row::Track { index, rect } if project.tracks[*index].clips.iter().any(|c| c.id == id) => Some(*rect),
            _ => None,
        }) else {
            return Grip::Trim;
        };
        let media = project.clip(id).is_some_and(|c| matches!(c.content, ClipContent::Audio(_) | ClipContent::Video(_) | ClipContent::Animation(_)));
        let y = (pos.y - row.top()) / row.height().max(1.0);
        match (edge, media) {
            (Edge::Right, true) if y < 1.0 / 3.0 => Grip::Loop,
            (Edge::Right, true) if y < 2.0 / 3.0 => Grip::Stretch,
            _ if y < 0.5 && !(edge == Edge::Right && media) => Grip::Loop,
            _ => Grip::Trim,
        }
    }

    fn hit_clip(&self, project: &Project, rows: &[Row], pos: Pos2) -> Option<(Uid, Edge)> {
        let Some(Row::Track { index, rect }) = Self::row_at(rows, pos.y) else {
            return None;
        };
        let track = &project.tracks[index];
        track.clips.iter().rev().find_map(|clip| {
            let r = clip_rect(&self.axis, rect, clip);
            if !r.contains(pos) {
                return None;
            }
            let zone = (r.width() / 4.0).min(6.0);
            let edge = if pos.x >= r.right() - zone {
                Edge::Right
            } else if pos.x <= r.left() + zone {
                Edge::Left
            } else {
                Edge::Body
            };
            Some((clip.id, edge))
        })
    }

    /// While playing with Follow on, keeps the playhead in the middle of the view. Called before
    /// any panel is drawn, so that the timeline editor, which shows the arranger's time, shows it
    /// as the arranger does in the same frame rather than as it was the frame before.
    pub fn follow_playhead(&mut self, session: &Session, pixels_per_point: f32) {
        self.axis.on_pixels(pixels_per_point);
        let transport = &session.transport;
        if transport.playing && transport.follow && self.content_rect.is_positive() && !matches!(self.drag, Drag::Seek) {
            self.axis.follow(self.content_rect, transport.playhead);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, video: &mut MediaCache) {
        self.lanes_shown = session.show_automation;
        session.arranger_zoom = self.axis.px_per_beat;
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let ruler = Rect::from_min_max(pos2(full.left() + HEADER_W, full.top()), pos2(full.right(), full.top() + RULER_H));
        let strip = Rect::from_min_max(pos2(ruler.left(), ruler.bottom()), pos2(ruler.right(), ruler.bottom() + super::sections::STRIP_H));
        let map = Rect::from_min_max(pos2(ruler.left(), full.bottom() - MAP_H), full.right_bottom());
        let map_corner = Rect::from_min_max(pos2(full.left(), map.top()), pos2(ruler.left(), full.bottom()));
        let headers = Rect::from_min_max(pos2(full.left(), strip.bottom()), pos2(ruler.left(), map.top()));
        let content = Rect::from_min_max(pos2(ruler.left(), strip.bottom()), pos2(full.right(), map.top()));
        let corner = Rect::from_min_max(full.min, pos2(ruler.left(), strip.bottom()));
        self.content_rect = content;
        self.axis.left = content.left();
        // What is on the grid is drawn where it is heard, through the song's swing.
        self.axis.swing(project.swing());

        let before = self.axis.clone();
        if !axis::alt_zoom(ui, content.union(headers), content.top(), &mut self.scroll_y, &mut self.vzoom, 0.3, 4.0) {
            axis::wheel(ui, full, &mut self.axis, &mut self.scroll_y);
        }
        axis::middle_pan(ui, full, &mut self.axis, &mut self.scroll_y, &mut self.panning);
        let total = self.total_height(project);
        self.scroll_y = self.scroll_y.clamp(0.0, (total + 80.0 - content.height()).max(0.0));

        // Panning sideways while playing hands the view back to the user; zooming keeps following.
        let sideways = self.panning || ui.input(|i| i.smooth_scroll_delta.x.abs() > i.smooth_scroll_delta.y.abs());
        if session.transport.playing && sideways && self.axis.px_per_beat == before.px_per_beat && self.axis.scroll != before.scroll {
            session.transport.follow = false;
        }
        if let Some(spot) = session.people.sought() {
            self.reveal(project, content, spot);
        }
        let rows = self.rows(project, content);
        let bypass = keymap::active(ui, Action::SnapBypass);
        self.show_people(ui, ruler.union(strip), headers, content, &rows, project, session);

        self.ruler(ui, ruler, project, session, bypass);
        self.sections.show(ui, strip, &self.axis, project, session, bypass);
        self.content(ui, content, &rows, project, session, bypass, video);
        self.lanes(ui, content, &rows, project, session);
        self.headers(ui, headers, &rows, project, session);
        self.map(ui, map, map_corner, content, project, session);

        // Beside the ruler: add a track, how many there are, and whether their lanes show.
        widgets::corner(ui, "corner", corner, |ui| {
            if widgets::segment(ui, false, "+ Track").on_hover_text("Add a track").clicked() {
                let id = project.add_track(project.next_track_name());
                session.selection.track = Some(id);
            }
            if widgets::segment(ui, false, "+ Return").on_hover_text(ADD_RETURN).clicked() {
                apply_group_action(project, session, GroupAction::AddReturn);
            }
            widgets::at_end(ui, |ui| {
                if widgets::segment(ui, session.show_automation, "A").on_hover_text(format!("Show automation lanes ({})", keymap::text(Action::ToggleAutomation))).clicked() {
                    session.show_automation = !session.show_automation;
                }
            });
            widgets::note_cell(ui, format!("{} tracks", project.first_return()));
        });

        let painter = ui.painter_at(content.union(ruler));
        for (color, beat, playing) in session.people.playheads() {
            if playing {
                axis::draw_playhead_in(&painter, content, &self.axis, beat, color.gamma_multiply(0.6));
            }
            axis::draw_playhead_marker(&painter, ruler, &self.axis, beat, color);
        }
        axis::draw_playhead(&painter, content, &self.axis, session.transport.playhead);
        if let Some(cue) = session.transport.cue {
            axis::draw_cue_marker(&painter, ruler, &self.axis, cue);
        }
        axis::draw_playhead_marker(&painter, ruler, &self.axis, session.transport.playhead, theme::playhead());
        ui.painter().vline(content.left() - 0.5, ruler.top()..=full.bottom(), Stroke::new(1.0_f32, theme::separator()));

        self.dropped_files(ui, content, &rows, project, session, video);

        self.shown = true;
        if self.panning {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
    }

    /// Where what the others' cursors may be on shows.
    #[allow(clippy::too_many_arguments)]
    fn show_people(&self, ui: &Ui, ruler: Rect, headers: Rect, content: Rect, rows: &[Row], project: &Project, session: &mut Session) {
        let people = &mut session.people;
        people.place_in_time(ui, On::Ruler, ruler, ruler, &self.axis);
        for row in rows {
            let track = row.id(project);
            match *row {
                Row::Track { rect, .. } | Row::Bus { rect, .. } => {
                    people.place_in_time(ui, On::Track(track), rect, content, &self.axis);
                    let head = Rect::from_x_y_ranges(headers.x_range(), rect.y_range());
                    people.place_whole(ui, On::Head(track), head, headers);
                }
                Row::Lane { lane, rect, .. } => people.place_in_time(ui, On::Lane(track, lane), rect, content, &self.axis),
            }
        }
        let end = rows.last().map_or(content.top(), |r| r.rect().bottom());
        people.place_below(ui, end, content, &self.axis);
    }

    /// Scrolls to a place in the song where it isn't in sight.
    fn reveal(&mut self, project: &Project, content: Rect, spot: Spot) {
        if let Some(beat) = spot.beat() {
            self.axis.reveal(content, beat);
        }
        // Inside a folded group, the group's row.
        let mut track = super::people::track_of(spot.on, project);
        while let Some(index) = track.and_then(|id| project.track_index(id)).filter(|i| project.hidden(*i)) {
            track = project.tracks[index].parent;
        }
        // Its lane where that shows, else the track itself, which comes first.
        let shows = |r: &&Row| match r {
            Row::Track { .. } | Row::Bus { .. } => Some(r.id(project)) == track,
            Row::Lane { track: id, lane, .. } => Some(*id) == track && matches!(spot.on, On::Lane(_, l) if l == *lane),
        };
        if let Some(rect) = self.rows(project, content).iter().rfind(shows).map(|r| r.rect())
            && (rect.top() < content.top() || rect.bottom() > content.bottom())
        {
            self.scroll_y = (self.scroll_y + rect.center().y - content.center().y).max(0.0);
        }
    }

    fn ruler(&mut self, ui: &mut Ui, rect: Rect, project: &mut Project, session: &mut Session, bypass: bool) {
        let response = ui.interact(rect, ui.id().with("ruler"), Sense::click_and_drag());
        super::widgets::name_area(&response, "Ruler");
        let painter = ui.painter_at(rect);
        axis::draw_ruler(&painter, rect, &self.axis, &project.bars(), Some(project.loop_range), session.transport.looping);
        let in_loop_strip = |y: f32| y < rect.top() + 9.0;
        let snap = session.grid.snap(self.axis.px_per_beat);

        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            self.drag = if in_loop_strip(origin.y) {
                Drag::Loop { anchor: snap.apply(self.axis.beat(origin.x), bypass).max(0.0) }
            } else {
                Drag::Seek
            };
        }
        if let Some(pos) = response.interact_pointer_pos() {
            let beat = snap.apply(self.axis.beat(pos.x), bypass).max(0.0);
            match self.drag {
                Drag::Loop { anchor } if response.dragged() => {
                    let (a, b) = if beat >= anchor { (anchor, beat) } else { (beat, anchor) };
                    if b - a >= snap.min_length() {
                        project.loop_range = (a, b);
                        session.transport.looping = true;
                    }
                }
                Drag::Seek if response.dragged() => session.transport.seek(beat),
                _ => {}
            }
            // The ruler puts the playhead where it is clicked or let go, and playing starts there.
            if response.clicked() {
                if in_loop_strip(pos.y) {
                    session.transport.looping = !session.transport.looping;
                } else {
                    session.transport.locate(beat);
                }
            }
        }
        if response.drag_stopped() {
            if matches!(self.drag, Drag::Seek) {
                let at = session.transport.playhead;
                session.transport.cue_at(at);
            }
            self.drag = Drag::None;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn content(&mut self, ui: &mut Ui, rect: Rect, rows: &[Row], project: &mut Project, session: &mut Session, bypass: bool, video: &mut MediaCache) {
        let response = ui.interact(rect, ui.id().with("content"), Sense::click_and_drag());
        super::widgets::name_area(&response, "Clips");
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::bg());
        for row in rows {
            if let Row::Track { index, rect: r } = row {
                let selected = session.selection.track == Some(project.tracks[*index].id);
                let fill = if selected {
                    theme::row_selected()
                } else if project.tracks[*index].group {
                    theme::panel_dark()
                } else if index % 2 == 0 {
                    theme::row()
                } else {
                    theme::row_alt()
                };
                painter.rect_filled(*r, 0.0, fill);
            }
            if let Row::Bus { rect: r, .. } = row {
                painter.rect_filled(*r, 0.0, if session.selection.track == Some(row.id(project)) { theme::row_selected() } else { theme::panel_dark() });
            }
        }
        let time = axis::SongTime::of(project);
        axis::draw_grid(&painter, rect, &self.axis, &time.bars, session.grid.snap(self.axis.px_per_beat));
        for row in rows {
            let Row::Track { index, rect: r } = *row else { continue };
            if !project.tracks[index].group || !r.intersects(rect) {
                continue;
            }
            let end = project.block_end(index);
            let members: Vec<&crate::model::Track> = project.tracks[index + 1..end].iter().filter(|t| !t.group && !t.clips.is_empty()).collect();
            if members.is_empty() {
                continue;
            }
            let inner = r.shrink2(vec2(0.0, 5.0));
            let lane = (inner.height() / members.len() as f32).clamp(2.0, 10.0);
            let top = inner.center().y - lane * members.len() as f32 * 0.5;
            for (k, t) in members.iter().enumerate() {
                let y = top + k as f32 * lane;
                for c in t.clips.iter().filter(|c| !c.muted) {
                    let (x0, x1) = (self.axis.x(c.start).max(rect.left()), self.axis.x(c.end()).min(rect.right()));
                    if x1 <= x0 {
                        continue;
                    }
                    let bar = Rect::from_min_max(pos2(x0, y + 0.5), pos2(x1.max(x0 + 1.0), y + lane - 0.5));
                    painter.rect_filled(bar, 0.0, c.tint(t.color).gamma_multiply(0.75));
                }
            }
        }
        let (a, b) = project.loop_range;
        if session.transport.looping {
            painter.rect_filled(
                Rect::from_x_y_ranges(self.axis.x(a)..=self.axis.x(b), rect.y_range()),
                0.0,
                theme::accent().gamma_multiply(0.04),
            );
        }
        for row in rows {
            painter.line_segment([pos2(rect.left(), row.rect().bottom()), pos2(rect.right(), row.rect().bottom())], Stroke::new(1.0_f32, theme::separator()));
        }

        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        if response.is_pointer_button_down_on() || response.clicked() || response.secondary_clicked() {
            session.focus = Focus::Arranger;
        }
        axis::click_locate(ui, &response, &self.axis, session);

        if session.tool != Tool::Pointer {
            self.tool_input(ui, &response, rows, project, session, bypass);
        }

        if session.tool == Tool::Pointer
            && response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let shift = keymap::active(ui, Action::AddToSelection);
            let gesture = keymap::gesture_held(ui, &[Action::CopyDrag, Action::ClipGain, Action::Slip]);
            let copy = gesture == Some(Action::CopyDrag);
            self.drag = match self.hit_clip(project, rows, origin) {
                Some((id, edge)) => {
                    if !session.selection.clips.contains(&id) {
                        session.selection.select_clip(id, shift && gesture.is_none());
                    }
                    session.pick_clip(project, id);
                    let fade = self.near_fade(project, rows, origin).filter(|_| gesture.is_none());
                    match edge {
                        Edge::Body if fade.is_some() => {
                            let handle = fade.map_or(Handle::In, |f| f.1);
                            let end = |c: &Clip| if handle == Handle::In { c.end_fades().0 } else { c.end_fades().1 };
                            let clips = session.selection.clips.iter().filter_map(|id| project.clip(*id));
                            let of = clips.filter(|c| c.kind() != crate::model::ClipKind::Midi).map(|c| (c.id, end(c))).collect();
                            let at = project.clip(id).map_or(0.0, |c| if handle == Handle::In { c.start + end(c) } else { c.end() - end(c) });
                            Drag::Fade { clip: id, handle, grab: origin.x - self.axis.x(at), of }
                        }
                        Edge::Body if gesture == Some(Action::ClipGain) => {
                            let content = project.clip(id).map(|c| c.content_at(self.axis.for_clip(c).written(origin.x) - c.start));
                            content.and_then(|at| GainDrag::start(project, session, id, at, origin.y)).map_or(Drag::None, Drag::Gain)
                        }
                        Edge::Body if gesture == Some(Action::Slip) => Drag::Slip(SlipDrag::start(project, session, id, None, self.axis.beat(origin.x))),
                        Edge::Body => {
                            let mut copies = Vec::new();
                            if copy {
                                let ids: Vec<Uid> = session.selection.clips.iter().copied().collect();
                                for id in ids {
                                    if let Some((t, c)) = project.locate_clip(id) {
                                        let mut dup = project.tracks[t].clips[c].clone();
                                        dup.id = project.new_id();
                                        copies.push(dup.id);
                                        project.tracks[t].clips.insert(c, dup);
                                    }
                                }
                            }
                            let items = session
                                .selection
                                .clips
                                .iter()
                                .filter_map(|id| {
                                    project.locate_clip(*id).map(|(t, c)| (*id, t, project.tracks[t].clips[c].start))
                                })
                                .collect();
                            egui::DragAndDrop::set_payload(
                                ui.ctx(),
                                ClipDrag {
                                    clips: session.selection.clips.iter().copied().collect(),
                                    sounding: session.selection.clips.iter().copied().filter(|id| project.clip(*id).is_some_and(crate::clip_sample::sounds)).collect(),
                                },
                            );
                            session.action_label = Some(if copy { "Copy Clips" } else { "Move Clips" }.into());
                            Drag::Move {
                                anchor_beat: self.axis.beat(origin.x),
                                anchor_track: Self::track_at_clamped(rows, origin.y),
                                primary: id,
                                items,
                                copies,
                            }
                        }
                        Edge::Right if self.grip(project, rows, id, Edge::Right, origin) == Grip::Stretch => {
                            session.action_label = Some("Stretch Clip".into());
                            Drag::Stretch { base: Box::new(project.clip(id).unwrap().clone()) }
                        }
                        edge => {
                            let looping = self.grip(project, rows, id, edge, origin) == Grip::Loop;
                            let clip = project.clip(id).unwrap();
                            let region = clip.active_loop();
                            session.action_label = Some(if looping { "Loop Clip" } else { "Resize Clip" }.into());
                            Drag::Resize { clip: id, edge, start: clip.start, length: clip.length, offset: clip.offset, looping, region }
                        }
                    }
                }
                None => Drag::Marquee {
                    origin,
                    base: if shift { session.selection.clips.clone() } else { BTreeSet::new() },
                },
            };
        }

        // Off the clips, or over a window in front of them: what is dragged is for what is there.
        let away = |p: Pos2| !rect.contains(p) || ui.ctx().layer_id_at(p).is_some_and(|l| l != response.layer_id);
        if response.dragged()
            && let Some(pos) = pointer
        {
            let snap = session.grid.snap(self.axis.px_per_beat);
            match &self.drag {
                Drag::Move { items, .. } if away(pos) => {
                    for (id, track, start) in items {
                        project.move_clip_to_track(*id, *track);
                        if let Some(clip) = project.clip_mut(*id) {
                            clip.start = *start;
                        }
                    }
                    self.new_track_hint = false;
                }
                Drag::Move { anchor_beat, anchor_track, primary, items, .. } => {
                    self.new_track_hint = pos.y > Self::tracks_end(rows, rect.top());
                    let primary_start = items.iter().find(|i| i.0 == *primary).map_or(0.0, |i| i.2);
                    let min_start = items.iter().map(|i| i.2).fold(f64::MAX, f64::min);
                    let target = snap.apply(primary_start + self.axis.beat(pos.x) - anchor_beat, bypass);
                    let delta = (target - primary_start).max(-min_start);
                    let n = project.first_return() as isize;
                    let lo = items.iter().map(|i| i.1).min().unwrap_or(0) as isize;
                    let hi = items.iter().map(|i| i.1).max().unwrap_or(0) as isize;
                    let dt = (Self::track_at_clamped(rows, pos.y) as isize - *anchor_track as isize).clamp(-lo, n - 1 - hi);
                    for (id, track, start) in items {
                        project.move_clip_to_track(*id, (*track as isize + dt) as usize);
                        if let Some(clip) = project.clip_mut(*id) {
                            clip.start = start + delta;
                        }
                    }
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                }
                Drag::Resize { clip, edge, start, length, offset, looping, region } => {
                    let beat = snap.apply(self.axis.beat(pos.x), bypass);
                    let min = snap.min_length();
                    let end = start + length;
                    let steps = axis::loop_steps(ui, session, project);
                    if let Some(c) = project.clip_mut(*clip) {
                        // One it hadn't yet is of all it played before the drag.
                        (c.offset, c.length) = (*offset, *length);
                        c.set_loop(looping.then(|| region.unwrap_or_else(|| c.natural_loop(steps))));
                        match edge {
                            Edge::Right => c.length = (beat - start).max(min),
                            Edge::Left => {
                                let mut s = beat.min(end - min).max(0.0);
                                if !c.allows_negative_offset() {
                                    s = s.max(start - offset);
                                }
                                c.start = s;
                                c.offset = offset + (s - start);
                                c.length = end - s;
                            }
                            Edge::Body => {}
                        }
                    }
                    super::cursor::trim(ui.ctx(), *edge == Edge::Right, if *looping { Grip::Loop } else { Grip::Trim });
                }
                Drag::Slip(slip) => {
                    let by = snap.apply(self.axis.beat(pos.x) - slip.from(), bypass);
                    session.action_label = Some(slip.drag(project, by, &mut |file| video.info(file).map(|i| i.duration)).into());
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
                Drag::Fade { clip, handle, grab, of } => {
                    let at = snap.apply(self.axis.beat(pos.x - grab), bypass);
                    let was = of.iter().find(|o| o.0 == *clip).map_or(0.0, |o| o.1);
                    let by = project.clip(*clip).map_or(0.0, |c| if *handle == Handle::In { at - c.start } else { c.end() - at } - was);
                    for (id, was) in of {
                        let Some(c) = project.clip_mut(*id) else { continue };
                        let fade = Some(was + by);
                        if *handle == Handle::In { c.set_end_fades(fade, None) } else { c.set_end_fades(None, fade) }
                    }
                    session.action_label = Some("Fade".into());
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
                Drag::Gain(gain) => session.action_label = Some(gain.drag(ui.ctx(), project, pos.y).into()),
                Drag::Stretch { base } => {
                    let length = (snap.apply(self.axis.beat(pos.x), bypass) - base.start).max(snap.min_length());
                    let spb = project.seconds_per_beat();
                    if let Some(c) = project.clip_mut(base.id) {
                        *c = (**base).clone();
                        c.stretch_to(length, spb);
                    }
                    super::cursor::trim(ui.ctx(), true, Grip::Stretch);
                }
                Drag::Marquee { origin, base } => {
                    let area = Rect::from_two_pos(*origin, pos);
                    let mut selected = base.clone();
                    for row in rows {
                        if let Row::Track { index, rect: r } = row {
                            for clip in &project.tracks[*index].clips {
                                if clip_rect(&self.axis, *r, clip).intersects(area) {
                                    selected.insert(clip.id);
                                }
                            }
                        }
                    }
                    session.selection.clips = selected;
                }
                Drag::Time { anchor, anchor_y, lanes } => {
                    let beat = snap.apply(self.axis.beat(pos.x), bypass).max(0.0);
                    let (start, end) = if beat >= *anchor { (*anchor, beat) } else { (beat, *anchor) };
                    let (top, bottom) = (anchor_y.min(pos.y), anchor_y.max(pos.y));
                    let crossed = rows.iter().filter(|r| r.rect().bottom() > top && r.rect().top() < bottom);
                    let selection = &mut session.selection;
                    if *lanes {
                        selection.time_lanes = crossed
                            .filter_map(|r| match r {
                                Row::Lane { track, lane, .. } => Some((*track, *lane)),
                                Row::Track { .. } | Row::Bus { .. } => None,
                            })
                            .collect();
                        selection.time_tracks.clear();
                    } else {
                        selection.time_tracks = crossed.filter_map(|r| match r {
                            Row::Track { index, .. } => Some(project.tracks[*index].id),
                            _ => None,
                        }).collect();
                        selection.time_lanes.clear();
                    }
                    session.selection.time = (end - start > 1e-9).then_some(TimeSelection { start, end });
                    session.slices = None;
                    ui.ctx().set_cursor_icon(CursorIcon::Text);
                }
                Drag::Erase => {
                    if let Some((id, _)) = self.hit_clip(project, rows, pos) {
                        project.remove_clips(&[id]);
                        session.selection.prune(project);
                        session.action_label = Some("Erase Clips".into());
                    }
                }
                _ => {}
            }
        }
        if response.drag_stopped() {
            if let Drag::Move { copies, .. } = &self.drag
                && ui.input(|i| i.pointer.latest_pos()).is_some_and(away)
            {
                project.remove_clips(copies);
            }
            if let Drag::Move { items, .. } = &self.drag
                && self.new_track_hint
                && ui.input(|i| i.pointer.latest_pos()).is_some_and(|p| !away(p))
            {
                let lo = items.iter().map(|i| i.1).min().unwrap_or(0);
                let hi = items.iter().map(|i| i.1).max().unwrap_or(0);
                let base = project.first_return();
                for k in 0..=(hi - lo) {
                    let name = items
                        .iter()
                        .find(|i| i.1 == lo + k)
                        .and_then(|i| project.clip(i.0))
                        .map_or(project.next_track_name(), |c| c.name.clone());
                    project.add_track(name);
                }
                for (id, track, _) in items {
                    project.move_clip_to_track(*id, base + (track - lo));
                }
                session.selection.track = project.tracks.get(base).map(|t| t.id);
                session.action_label = Some("Move to New Track".into());
            }
            self.new_track_hint = false;
            self.drag = Drag::None;
        }

        let latest = ui.input(|i| i.pointer.latest_pos());
        // A file from the browser or a clip from the bank, as long as it would be.
        let held = match (response.dnd_hover_payload::<FileDrag>(), response.dnd_hover_payload::<BankDrag>()) {
            (Some(_), _) => Some(project.beats_per_bar as f64),
            (_, Some(entry)) => project.bank_entry(entry.0).map(|e| e.clip.length),
            _ => None,
        };
        if let Some(length) = held
            && let Some(pos) = latest
        {
            let beat = session.grid.snap(self.axis.px_per_beat).floor(self.axis.beat(pos.x), bypass).max(0.0);
            // On a track or one of its lanes, the track; else (the returns' and the master's rows
            // too) a new one.
            let row = Self::row_at(rows, pos.y).and_then(|r| r.track()).and_then(|t| rows.iter().find(|x| matches!(x, Row::Track { index, .. } if *index == t))).map(|x| x.rect());
            let target = row.unwrap_or_else(|| {
                let top = Self::tracks_end(rows, rect.top());
                Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), 64.0))
            });
            painter.rect_filled(target, 0.0, theme::accent().gamma_multiply(0.08));
            let ghost = Rect::from_min_max(
                pos2(self.axis.x(beat), target.top() + 2.0),
                pos2(self.axis.x(beat + length), target.bottom() - 2.0),
            );
            painter.rect_stroke(ghost, 0.0, Stroke::new(1.5_f32, theme::accent()), StrokeKind::Inside);
            if row.is_none() {
                painter.text(target.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, "New track", FontId::proportional(12.0), theme::accent());
            }
        }
        if let Some(file) = widgets::released::<FileDrag>(&response)
            && let Some(pos) = latest
        {
            let beat = session.grid.snap(self.axis.px_per_beat).floor(self.axis.beat(pos.x), bypass).max(0.0);
            let track = Self::row_at(rows, pos.y).and_then(|r| r.track());
            match super::media::import_file(project, video, track, beat, &file.0) {
                Ok(id) => {
                    super::media::queue_auto_stretch(project, session, id);
                    session.selection.select_clip(id, false);
                    session.selection.track = project.clip_track(id).map(|t| t.id);
                    let name = file.0.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                    session.action_label = Some(format!("Import {name}"));
                }
                Err(e) => session.status = Some((e, std::time::Instant::now())),
            }
        }
        if let Some(entry) = widgets::released::<BankDrag>(&response)
            && let Some(pos) = latest
        {
            let beat = session.grid.snap(self.axis.px_per_beat).floor(self.axis.beat(pos.x), bypass).max(0.0);
            let track = Self::row_at(rows, pos.y).and_then(|r| r.track());
            if let Some(id) = project.place_from_bank(entry.0, track, beat) {
                session.selection.select_clip(id, false);
                session.selection.track = project.clip_track(id).map(|t| t.id);
                session.action_label = Some("Add Clip from Bank".into());
            }
        }

        if session.tool == Tool::Pointer
            && response.clicked()
            && let Some(pos) = pointer
        {
            let shift = keymap::active(ui, Action::AddToSelection);
            match self.hit_clip(project, rows, pos) {
                Some((id, _)) => {
                    session.selection.select_clip(id, shift);
                    if !shift {
                        focus_clip(project, session, id);
                    }
                    // Playing starts from the clip clicked.
                    if let Some(c) = project.clip(id) {
                        session.transport.cue_at(c.start);
                    }
                }
                None => {
                    if !shift {
                        session.selection.clips.clear();
                        session.selection.time = None;
                    }
                    session.selection.track = Self::row_at(rows, pos.y).map(|r| r.id(project));
                }
            }
        }

        if session.tool == Tool::Pointer
            && response.double_clicked()
            && let Some(pos) = pointer
        {
            match self.hit_clip(project, rows, pos) {
                Some((id, _)) => session.open_clip(project, id, Some(crate::ui::layout::View::Arranger)),
                None => match Self::row_at(rows, pos.y) {
                    Some(Row::Track { index, .. }) if !project.tracks[index].group => {
                        let start = session.grid.snap(self.axis.px_per_beat).floor(self.axis.beat(pos.x), bypass).max(0.0);
                        let clip = project.new_clip(ClipKind::Midi, start, project.beats_per_bar as f64);
                        let id = clip.id;
                        project.tracks[index].clips.push(clip);
                        session.selection.select_clip(id, false);
                        session.open_clip(project, id, Some(crate::ui::layout::View::Arranger));
                    }
                    Some(_) => {}
                    None => {
                        let id = project.add_track(project.next_track_name());
                        session.selection.track = Some(id);
                    }
                },
            }
        }

        if response.secondary_clicked()
            && let Some(pos) = pointer
        {
            self.context = Some(match self.hit_clip(project, rows, pos) {
                Some((id, _)) => {
                    if !session.selection.clips.contains(&id) {
                        session.selection.select_clip(id, false);
                    }
                    ContextTarget::Clip(id)
                }
                None => ContextTarget::Empty {
                    track: Self::row_at(rows, pos.y).and_then(|r| r.track()),
                    beat: session.grid.snap(self.axis.px_per_beat).floor(self.axis.beat(pos.x), bypass).max(0.0),
                },
            });
        }
        response.context_menu(|ui| self.context_menu(ui, project, session, video));

        if matches!(self.drag, Drag::None)
            && let Some(pos) = response.hover_pos()
            && let Some((id, edge)) = self.hit_clip(project, rows, pos)
            && edge != Edge::Body
        {
            super::cursor::trim(ui.ctx(), edge == Edge::Right, self.grip(project, rows, id, edge, pos));
        }
        let hovered = response.hover_pos().filter(|_| matches!(self.drag, Drag::None) && session.tool == Tool::Pointer);
        let hot = match &self.drag {
            Drag::Fade { clip, handle, .. } => Some((*clip, *handle)),
            _ => hovered.and_then(|pos| self.near_fade(project, rows, pos)),
        };
        if hot.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        let hovered = hovered.and_then(|pos| self.hit_clip(project, rows, pos)).map(|h| h.0);

        let active: Vec<Uid> = match &self.drag {
            Drag::Move { items, .. } => items.iter().map(|i| i.0).collect(),
            Drag::Resize { clip, .. } => vec![*clip],
            Drag::Stretch { base } => vec![base.id],
            _ => Vec::new(),
        };
        let opacity = crate::config::settings().clip_opacity as f32;
        for pass in [false, true] {
            for row in rows {
                if let Row::Track { index, rect: r } = row {
                    if !r.intersects(rect) {
                        continue;
                    }
                    for clip in &project.tracks[*index].clips {
                        if active.contains(&clip.id) != pass {
                            continue;
                        }
                        let cr = clip_rect(&self.axis, *r, clip);
                        if cr.intersects(rect) {
                            let looks = Looks::of(ui.ctx(), video, clip, project.seconds_per_beat());
                            paint_clip(&painter, cr, clip, clip.tint(project.tracks[*index].color), &self.axis, session.selection.clips.contains(&clip.id), looks.film(), looks.wave(), opacity);
                            if session.tool == Tool::Pointer && (hovered == Some(clip.id) || session.selection.clips.contains(&clip.id)) {
                                let ink = theme::contrast_text(theme::clip_body(clip.tint(project.tracks[*index].color), true, clip.muted, opacity));
                                for (handle, p) in self.fade_handles(*r, clip) {
                                    handle.paint(&painter, p, hot == Some((clip.id, handle)), ink);
                                }
                            }
                            if session.transport.recording_clip == Some(clip.id) {
                                painter.rect_stroke(cr, 0.0, Stroke::new(2.0_f32, theme::arm()), StrokeKind::Inside);
                            }
                        }
                    }
                }
            }
        }

        if let Drag::Marquee { origin, .. } = &self.drag
            && let Some(pos) = pointer
        {
            let area = Rect::from_two_pos(*origin, pos);
            painter.rect_filled(area, 0.0, theme::select().gamma_multiply(0.06));
            painter.rect_stroke(area, 0.0, Stroke::new(1.0_f32, theme::select().gamma_multiply(0.5)), StrokeKind::Inside);
        }

        if self.new_track_hint {
            let top = Self::tracks_end(rows, rect.top());
            let hint = Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), 64.0));
            painter.rect_filled(hint, 0.0, theme::accent().gamma_multiply(0.08));
            painter.text(hint.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, "New track", FontId::proportional(12.0), theme::accent());
        }

        if let Some(time) = session.selection.time {
            let (x0, x1) = (self.axis.x(time.start), self.axis.x(time.end));
            for row in rows {
                let chosen = match *row {
                    Row::Track { index, .. } => session.selection.time_tracks.contains(&project.tracks[index].id),
                    Row::Bus { .. } => false,
                    Row::Lane { track, lane, .. } => session.selection.time_lanes.contains(&(track, lane)),
                };
                if chosen {
                    let band = Rect::from_x_y_ranges(x0..=x1, row.rect().y_range());
                    painter.rect_filled(band, 0.0, theme::select().gamma_multiply(0.12));
                }
            }
            for x in [x0, x1] {
                painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, theme::select().gamma_multiply(0.6)));
            }
        }

        if let Some(pos) = response.hover_pos() {
            match session.tool {
                Tool::Slice => {
                    ui.ctx().set_cursor_icon(CursorIcon::Cell);
                    if let Some(Row::Track { rect: r, .. }) = Self::row_at(rows, pos.y)
                        && self.hit_clip(project, rows, pos).is_some()
                    {
                        let x = self.axis.x(session.grid.snap(self.axis.px_per_beat).apply(self.axis.beat(pos.x), bypass));
                        painter.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], Stroke::new(1.5_f32, theme::select()));
                    }
                }
                Tool::Time if matches!(self.drag, Drag::None) => ui.ctx().set_cursor_icon(CursorIcon::Text),
                Tool::Pen | Tool::Brush if matches!(self.drag, Drag::None) => ui.ctx().set_cursor_icon(CursorIcon::Alias),
                Tool::Erase => ui.ctx().set_cursor_icon(CursorIcon::NoDrop),
                _ => {}
            }
        }
    }

    fn tool_input(&mut self, ui: &mut Ui, response: &egui::Response, rows: &[Row], project: &mut Project, session: &mut Session, bypass: bool) {
        let snap = session.grid.snap(self.axis.px_per_beat);
        let shift = keymap::active(ui, Action::AddToSelection);
        let slice_all = keymap::active(ui, Action::SliceAll);
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let beat = self.axis.beat(origin.x);
            match session.tool {
                Tool::Time => {
                    self.drag = Drag::Time {
                        anchor: snap.apply(beat, bypass).max(0.0),
                        anchor_y: origin.y,
                        lanes: matches!(Self::row_at(rows, origin.y), Some(Row::Lane { .. })),
                    };
                }
                Tool::Pen | Tool::Brush => {
                    if self.hit_clip(project, rows, origin).is_none()
                        && let Some(Row::Track { index, .. }) = Self::row_at(rows, origin.y)
                        && !project.tracks[index].group
                    {
                        let start = snap.floor(beat, bypass).max(0.0);
                        let length = snap.min_length();
                        let clip = project.new_clip(ClipKind::Midi, start, length);
                        let id = clip.id;
                        project.tracks[index].clips.push(clip);
                        session.selection.select_clip(id, false);
                        session.selection.track = Some(project.tracks[index].id);
                        session.action_label = Some("Draw Clip".into());
                        self.drag = Drag::Resize { clip: id, edge: Edge::Right, start, length, offset: 0.0, looping: false, region: None };
                    }
                }
                Tool::Erase => {
                    self.drag = Drag::Erase;
                    if let Some((id, _)) = self.hit_clip(project, rows, origin) {
                        project.remove_clips(&[id]);
                        session.selection.prune(project);
                        session.action_label = Some("Erase Clips".into());
                    }
                }
                _ => {}
            }
        }
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let beat = self.axis.beat(pos.x);
            let hit = self.hit_clip(project, rows, pos);
            match session.tool {
                Tool::Time => {
                    session.selection.time = None;
                    if let Some(row) = Self::row_at(rows, pos.y) {
                        let id = row.id(project);
                        session.selection.track = Some(id);
                        match row {
                            Row::Lane { lane, .. } => {
                                session.selection.lane = Some((id, lane));
                                session.selection.time_lanes = [(id, lane)].into();
                                session.selection.time_tracks.clear();
                            }
                            Row::Track { .. } => {
                                session.selection.time_tracks = [id].into();
                                session.selection.time_lanes.clear();
                            }
                            // A return and the master have no clips to take a time of.
                            Row::Bus { .. } => {
                                session.selection.time_tracks.clear();
                                session.selection.time_lanes.clear();
                            }
                        }
                    }
                }
                Tool::Pen | Tool::Brush => match hit {
                    Some((id, _)) => {
                        session.selection.select_clip(id, shift);
                        if !shift {
                            focus_clip(project, session, id);
                        }
                    }
                    None => {
                        if let Some(Row::Track { index, .. }) = Self::row_at(rows, pos.y)
                            && !project.tracks[index].group
                        {
                            let start = snap.floor(beat, bypass).max(0.0);
                            let clip = project.new_clip(ClipKind::Midi, start, project.beats_per_bar as f64);
                            let id = clip.id;
                            project.tracks[index].clips.push(clip);
                            session.selection.select_clip(id, false);
                            session.selection.track = Some(project.tracks[index].id);
                            session.action_label = Some("Draw Clip".into());
                        }
                    }
                },
                Tool::Erase => {
                    if let Some((id, _)) = hit {
                        project.remove_clips(&[id]);
                        session.selection.prune(project);
                        session.action_label = Some("Erase Clip".into());
                    }
                }
                Tool::Slice => {
                    let at = snap.apply(beat, bypass);
                    if let Some(label) = crate::ops::slice(project, &mut session.selection, hit.map(|h| h.0), at, slice_all) {
                        session.action_label = Some(label.into());
                    }
                }
                Tool::Pointer => {}
            }
        }
    }

    fn context_menu(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, video: &mut MediaCache) {
        match self.context {
            Some(ContextTarget::Clip(id)) => {
                let ids: Vec<Uid> = session.selection.clips.iter().copied().collect();
                if crate::ui::widgets::menu_item(ui, "Open in Editor").clicked() {
                    session.open_clip(project, id, Some(crate::ui::layout::View::Arranger));
                    ui.close();
                }
                if crate::ui::widgets::menu_item(ui, "Duplicate").clicked() {
                    let new = project.duplicate_clips(&ids);
                    session.selection.clips = new.into_iter().collect();
                    ui.close();
                }
                for (bounce, name, action) in [(Bounce::PreFx, "Bounce in Place (Pre-FX)", Action::Bounce), (Bounce::PostFx, "Bounce to New Track (Post-FX)", Action::BouncePostFx)] {
                    let takes = ids.iter().chain([&id]).any(|c| project.clip(*c).is_some_and(|c| bounce.takes(c)));
                    if takes && crate::ui::widgets::menu_item_shortcut(ui, name, &keymap::text(action)).clicked() {
                        if !session.selection.clips.contains(&id) {
                            session.selection.select_clip(id, false);
                        }
                        session.selection.time = None;
                        session.bounce_request = Some(bounce);
                        ui.close();
                    }
                }
                let linked = ids.iter().chain([&id]).any(|c| project.clip(*c).is_some_and(|c| c.link.is_some()));
                if ids.len() > 1 && crate::ui::widgets::menu_item_shortcut(ui, "Link Identical Clips", &keymap::text(Action::LinkClips)).clicked() {
                    match project.link_clips(&ids) {
                        0 => session.status = Some(("None of the selected clips are identical".into(), std::time::Instant::now())),
                        n => session.action_label = Some(format!("Link {n} Clips")),
                    }
                    ui.close();
                }
                if linked && crate::ui::widgets::menu_item_shortcut(ui, "Unlink", &keymap::text(Action::UnlinkClips)).clicked() {
                    let mut chosen = ids.clone();
                    chosen.push(id);
                    project.unlink_clips(&chosen);
                    session.action_label = Some("Unlink Clips".into());
                    ui.close();
                }
                if crate::ui::widgets::menu_item(ui, "Toggle Mute").clicked() {
                    for id in &ids {
                        if let Some(c) = project.clip_mut(*id) {
                            c.muted = !c.muted;
                        }
                    }
                    ui.close();
                }
                if crate::ui::widgets::menu_item(ui, "Delete").clicked() {
                    project.remove_clips(&ids);
                    session.selection.prune(project);
                    ui.close();
                }
            }
            Some(ContextTarget::Empty { track, beat }) => {
                if let Some(index) = track.filter(|t| project.tracks.get(*t).is_some_and(|t| t.group)) {
                    if crate::ui::widgets::menu_item(ui, "Add Track to Group").clicked() {
                        let group = project.tracks[index].id;
                        let id = project.add_track_in("Track", Some(group));
                        session.selection.track = Some(id);
                        ui.close();
                    }
                } else if let Some(track) = track {
                    for kind in ClipKind::ALL {
                        if crate::ui::widgets::menu_item(ui, format!("New {} Clip", kind.label())).clicked() {
                            let clip = project.new_clip(kind, beat, project.beats_per_bar as f64 * 2.0);
                            let id = clip.id;
                            project.tracks[track].clips.push(clip);
                            session.selection.select_clip(id, false);
                            session.open_clip(project, id, Some(crate::ui::layout::View::Arranger));
                            ui.close();
                        }
                    }
                    for kind in [ClipKind::Video, ClipKind::Audio] {
                        if crate::ui::widgets::menu_item(ui, format!("Import {}…", kind.label())).clicked() {
                            ui.close();
                            if let Some(path) = super::media::pick(kind, &format!("Choose {} file", kind.label().to_lowercase()))
                                && let Some(clip) = project.media_clip(&path, beat, project.beats_per_bar as f64 * 4.0)
                            {
                                let id = clip.id;
                                project.tracks[track].clips.push(clip);
                                super::media::fit_length(project, id, video);
                                super::media::queue_auto_stretch(project, session, id);
                                session.action_label = Some(format!("Import {}", kind.label()));
                                session.selection.select_clip(id, false);
                                session.open_clip(project, id, Some(crate::ui::layout::View::Arranger));
                            }
                        }
                    }
                }
                if crate::ui::widgets::menu_item(ui, "Set Loop Here").clicked() {
                    project.loop_range = (beat, beat + project.beats_per_bar as f64 * 4.0);
                    session.transport.looping = true;
                    ui.close();
                }
                if crate::ui::widgets::menu_item(ui, "Add Track").clicked() {
                    project.add_track(project.next_track_name());
                    ui.close();
                }
                if crate::ui::widgets::menu_item(ui, "Add Return").on_hover_text(ADD_RETURN).clicked() {
                    apply_group_action(project, session, GroupAction::AddReturn);
                    ui.close();
                }
            }
            None => {
                ui.close();
            }
        }
    }

    fn lanes(&mut self, ui: &mut Ui, content: Rect, rows: &[Row], project: &mut Project, session: &mut Session) {
        let snap = session.grid.snap(self.axis.px_per_beat);
        let time = axis::SongTime::of(project);
        for row in rows {
            let Row::Lane { track, lane, rect, .. } = *row else { continue };
            let r = rect.intersect(content);
            if r.height() <= 1.0 {
                continue;
            }
            let Some(t) = project.track_mut(track) else { continue };
            let target = t.automation[lane].target;
            let Some(param) = t.param(target).cloned() else { continue };
            let color = t.color;
            let id = ui.id().with(("lane", t.id, lane));
            let lane_rect = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 1.0));
            let mut child = ui.new_child(UiBuilder::new().max_rect(r));
            child.set_clip_rect(r);
            // In the arranger a lane's points move where they are; new ones are drawn with the pen.
            // A click with the select tool opens the lane in the automation editor instead.
            let response = lane_editor(&mut child, lane_rect, id, &mut t.automation[lane].points, &param, &self.axis, snap, color, &time.bars, session.tool != Tool::Time, session.tool.draws());
            axis::click_locate(ui, &response, &self.axis, session);
            let track_id = track;
            if response.clicked() && session.tool == Tool::Pointer {
                session.open_lane(track_id, lane, Some(crate::ui::layout::View::Arranger));
            }
            if response.clicked() || response.drag_started() {
                session.focus = Focus::Arranger;
                session.selection.lane = Some((track_id, lane));
                session.selection.track = Some(track_id);
            }
            // With the Time tool a click picks this lane for the next time selection or paste.
            if response.clicked() && session.tool == Tool::Time {
                session.selection.time = None;
                session.selection.time_tracks.clear();
                session.selection.time_lanes = [(track_id, lane)].into();
            }
            if let Some(time) = session.selection.time.filter(|_| session.selection.time_lanes.contains(&(track_id, lane))) {
                let band = Rect::from_x_y_ranges(self.axis.x(time.start)..=self.axis.x(time.end), lane_rect.y_range());
                ui.painter_at(r).rect_filled(band, 0.0, theme::select().gamma_multiply(0.18));
            }
            ui.painter_at(content).line_segment([pos2(content.left(), rect.bottom()), pos2(content.right(), rect.bottom())], Stroke::new(1.0_f32, theme::separator()));
        }
    }

    fn headers(&mut self, ui: &mut Ui, area: Rect, rows: &[Row], project: &mut Project, session: &mut Session) {
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, theme::panel());
        let mut remove_lane = None;
        let mut group_action: Option<GroupAction> = None;
        let mut link_track: Option<Uid> = None;
        for row in rows {
            let rect = Rect::from_min_max(pos2(area.left(), row.rect().top()), pos2(area.right(), row.rect().bottom()));
            if !rect.intersects(area) {
                continue;
            }
            let visible = rect.intersect(area);
            match *row {
                Row::Track { index, .. } => {
                    let depth = project.depth(index);
                    let ancestors = ancestry(project, index);
                    let groups: Vec<(Uid, String)> = project
                        .tracks
                        .iter()
                        .filter(|t| t.group && t.id != project.tracks[index].id && !project.is_inside(t.id, project.tracks[index].id))
                        .map(|t| (t.id, t.name.clone()))
                        .collect();
                    let parent = project.tracks[index].parent;
                    let members = project.block_end(index) - index - 1;
                    let track = &mut project.tracks[index];
                    let id = track.id;
                    let chosen = session.selection.selected_tracks();
                    let selected = chosen.contains(&track.id);
                    let response = ui.interact(visible, ui.id().with(("track_header", track.id)), Sense::click_and_drag());
                    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &track.name));
                    if response.dragged() {
                        let ids = if selected && chosen.len() > 1 { chosen.clone() } else { vec![id] };
                        response.dnd_set_drag_payload(TrackDrag(ids));
                    }
                    if response.clicked() || response.double_clicked() {
                        // Adding to the selection only selects: the panel beside stays on what it shows.
                        if keymap::active(ui, Action::AddToSelection) {
                            session.selection.toggle_track(track.id);
                        } else {
                            session.selection.clips.clear();
                            session.selection.time = None;
                            session.selection.tracks.clear();
                            session.selection.track = Some(track.id);
                            session.show_view_beside(crate::ui::layout::View::Devices, crate::ui::layout::View::Arranger);
                        }
                        session.focus = Focus::Arranger;
                    }
                    response.context_menu(|ui| {
                        automation_items(ui, track, session);
                        if crate::ui::widgets::menu_item(ui, "Link Identical Clips").on_hover_text("Find clips on this track that are exact copies and link them, so editing one edits all").clicked() {
                            link_track = Some(id);
                            ui.close();
                        }
                        for (text, below) in [("Add Track Above", false), ("Add Track Below", true)] {
                            if crate::ui::widgets::menu_item(ui, text).clicked() {
                                group_action = Some(GroupAction::AddBeside(id, below));
                                ui.close();
                            }
                        }
                        if crate::ui::widgets::menu_item_shortcut(ui, "Group", &keymap::text(Action::Group)).clicked() {
                            group_action = Some(GroupAction::Group(if selected && chosen.len() > 1 { chosen.clone() } else { vec![id] }));
                            ui.close();
                        }
                        if track.group {
                            if crate::ui::widgets::menu_item_shortcut(ui, "Ungroup", &keymap::text(Action::Ungroup)).clicked() {
                                group_action = Some(GroupAction::Ungroup(id));
                                ui.close();
                            }
                            if crate::ui::widgets::menu_item(ui, "Add Track to Group").clicked() {
                                group_action = Some(GroupAction::AddInside(id));
                                ui.close();
                            }
                        }
                        crate::ui::widgets::submenu(ui, "Move to Group", |ui| {
                            if ui.add_enabled_ui(parent.is_some(), |ui| crate::ui::widgets::menu_item(ui, "Top Level")).inner.clicked() {
                                group_action = Some(GroupAction::Move(id, None));
                                ui.close();
                            }
                            for (g, name) in &groups {
                                if ui.add_enabled_ui(parent != Some(*g), |ui| crate::ui::widgets::menu_item(ui, name)).inner.clicked() {
                                    group_action = Some(GroupAction::Move(id, Some(*g)));
                                    ui.close();
                                }
                            }
                        });
                        if crate::ui::widgets::menu_item(ui, "Move Up").clicked() {
                            group_action = Some(GroupAction::Shift(id, true));
                            ui.close();
                        }
                        if crate::ui::widgets::menu_item(ui, "Move Down").clicked() {
                            group_action = Some(GroupAction::Shift(id, false));
                            ui.close();
                        }
                        if crate::ui::widgets::menu_item(ui, if track.group { "Delete Group and Tracks" } else { "Delete Track" }).clicked() {
                            group_action = Some(GroupAction::Delete(id));
                            ui.close();
                        }
                    });
                    let p = ui.painter_at(visible);
                    p.rect_filled(rect, 0.0, if selected { theme::row_selected() } else if track.group { theme::panel_dark() } else { theme::panel() });
                    for (level, color) in ancestors.iter().rev().enumerate() {
                        p.rect_filled(Rect::from_min_size(pos2(rect.left() + level as f32 * INDENT, rect.top()), vec2(3.0, rect.height())), 0.0, color.gamma_multiply(0.7));
                    }
                    let left = rect.left() + depth as f32 * INDENT;
                    p.rect_filled(Rect::from_min_size(pos2(left, rect.top()), vec2(4.0, rect.height())), 0.0, track.color);
                    let mut text_x = left + 12.0;
                    if track.group {
                        if widgets::fold_toggle(ui, &p, pos2(left + 16.0, rect.top() + 12.0), ui.id().with(("group_toggle", id)), track.collapsed).clicked() {
                            track.collapsed = !track.collapsed;
                        }
                        text_x += 16.0;
                    }
                    p.text(
                        pos2(text_x, rect.top() + 12.0),
                        Align2::LEFT_CENTER,
                        &track.name,
                        FontId::proportional(12.5),
                        if selected { theme::text() } else { theme::text().gamma_multiply(0.85) },
                    );
                    let mut subtitle = if track.group {
                        format!("Group · {members} track{}{}", if members == 1 { "" } else { "s" }, if track.collapsed { " · collapsed" } else { "" })
                    } else {
                        ClipKind::ALL
                            .iter()
                            .filter(|k| track.clips.iter().any(|c| c.kind() == **k))
                            .map(|k| k.label())
                            .collect::<Vec<_>>()
                            .join(" · ")
                    };
                    let latency = session.latency.get(&track.id).map_or(0, |l| l.0);
                    if latency > 0 {
                        let text = format!("{} latency", session.latency_text(latency));
                        subtitle = if subtitle.is_empty() { text } else { format!("{subtitle} · {text}") };
                    }
                    if !subtitle.is_empty() && rect.height() > 34.0 {
                        let line = p.text(pos2(text_x, rect.top() + 28.0), Align2::LEFT_CENTER, subtitle, FontId::proportional(10.0), theme::text_dim());
                        if let Some(hint) = session.latency_hint(track.id).filter(|_| latency > 0) {
                            ui.interact(line.intersect(visible), ui.id().with(("track_latency", track.id)), Sense::hover()).on_hover_text(hint);
                        }
                    }
                    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0_f32, theme::separator()));
                    // Its input and monitoring all along its bottom, where it is tall enough for a row of
                    // them, the line under them that of the header; the meter ends over them.
                    let row = Rect::from_min_max(pos2(text_x - 8.0, rect.bottom() - widgets::rows_height(1) - 0.5), pos2(rect.right(), rect.bottom() + 0.5));
                    let inputs = !track.group && rect.height() >= 58.0;
                    let peak = session.meters.get(&track.id).copied().unwrap_or_default();
                    let meter_bottom = if inputs { row.top() - 4.0 } else { rect.bottom() - 6.0 };
                    widgets::paint_meter(&p, Rect::from_min_max(pos2(rect.right() - 9.0, rect.top() + 26.0), pos2(rect.right() - 4.0, meter_bottom)), peak);
                    if inputs && row.intersects(area) {
                        let mut child = ui.new_child(UiBuilder::new().max_rect(row));
                        child.set_clip_rect(visible);
                        crate::ui::track_input::row(&mut child, row, project, index, session.inputs.as_ref());
                    }
                    header_chips(ui, area, visible, rect, &mut project.tracks[index], true);
                }
                Row::Bus { index, .. } => {
                    let track = match index {
                        Some(i) => &mut project.tracks[i],
                        None => &mut project.master,
                    };
                    let id = track.id;
                    let selected = session.selection.selected_tracks().contains(&id);
                    // The returns are dragged among themselves; the master stays where it is.
                    let sense = if index.is_some() { Sense::click_and_drag() } else { Sense::click() };
                    let response = ui.interact(visible, ui.id().with(("track_header", id)), sense);
                    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &track.name));
                    if response.dragged() {
                        response.dnd_set_drag_payload(TrackDrag(vec![id]));
                    }
                    if response.clicked() {
                        session.selection.clips.clear();
                        session.selection.time = None;
                        session.selection.tracks.clear();
                        session.selection.track = Some(id);
                        session.show_view_beside(crate::ui::layout::View::Devices, crate::ui::layout::View::Arranger);
                        session.focus = Focus::Arranger;
                    }
                    response.context_menu(|ui| {
                        automation_items(ui, track, session);
                        if index.is_some() {
                            return_items(ui, id, ["Move Up", "Move Down"], &mut group_action);
                        }
                    });
                    let p = ui.painter_at(visible);
                    p.rect_filled(rect, 0.0, if selected { theme::row_selected() } else { theme::panel() });
                    p.rect_filled(Rect::from_min_size(rect.left_top(), vec2(4.0, rect.height())), 0.0, track.color);
                    p.text(
                        pos2(rect.left() + 12.0, rect.top() + 12.0),
                        Align2::LEFT_CENTER,
                        &track.name,
                        FontId::proportional(12.5),
                        if selected { theme::text() } else { theme::text().gamma_multiply(0.85) },
                    );
                    if index.is_some() && rect.height() > 34.0 {
                        let latency = session.latency.get(&id).map_or(0, |l| l.0);
                        let subtitle = if latency > 0 { format!("Return · {} latency", session.latency_text(latency)) } else { "Return".into() };
                        let line = p.text(pos2(rect.left() + 12.0, rect.top() + 28.0), Align2::LEFT_CENTER, subtitle, FontId::proportional(10.0), theme::text_dim());
                        if let Some(hint) = session.latency_hint(id).filter(|_| latency > 0) {
                            ui.interact(line.intersect(visible), ui.id().with(("track_latency", id)), Sense::hover()).on_hover_text(hint);
                        }
                    }
                    p.line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0_f32, theme::separator()));
                    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0_f32, theme::separator()));
                    let peak = session.meters.get(&id).copied().unwrap_or_default();
                    widgets::paint_meter(&p, Rect::from_min_max(pos2(rect.right() - 9.0, rect.top() + 26.0), pos2(rect.right() - 4.0, rect.bottom() - 6.0)), peak);
                    header_chips(ui, area, visible, rect, track, index.is_some());
                }
                Row::Lane { track, index, lane, .. } => {
                    let Some(t) = project.track(track) else { continue };
                    let target = t.automation[lane].target;
                    let selected = session.selection.lane == Some((t.id, lane));
                    let response = ui.interact(visible, ui.id().with(("lane_header", t.id, lane)), Sense::click());
                    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, t.param_label(target)));
                    if response.clicked() {
                        session.open_lane(t.id, lane, Some(crate::ui::layout::View::Arranger));
                        session.focus = Focus::Arranger;
                    }
                    let tid = t.id;
                    response.context_menu(|ui| {
                        if crate::ui::widgets::menu_item(ui, "Remove Lane").clicked() {
                            remove_lane = Some((tid, lane));
                            ui.close();
                        }
                        if crate::ui::widgets::menu_item(ui, "Clear Points").clicked() {
                            if let Some(t) = project.track_mut(tid) {
                                t.automation[lane].points.clear();
                            }
                            ui.close();
                        }
                    });
                    let depth = index.map_or(0, |i| project.depth(i));
                    let ancestors = index.map_or(Vec::new(), |i| ancestry(project, i));
                    let Some(t) = project.track(track) else { continue };
                    let p = ui.painter_at(visible);
                    p.rect_filled(rect, 0.0, if selected { theme::row_selected() } else { theme::panel_dark() });
                    for (level, color) in ancestors.iter().rev().enumerate() {
                        p.rect_filled(Rect::from_min_size(pos2(rect.left() + level as f32 * INDENT, rect.top()), vec2(3.0, rect.height())), 0.0, color.gamma_multiply(0.7));
                    }
                    let left = rect.left() + depth as f32 * INDENT;
                    p.rect_filled(Rect::from_min_size(pos2(left, rect.top()), vec2(4.0, rect.height())), 0.0, t.color.gamma_multiply(0.5));
                    p.text(pos2(left + 20.0, rect.top() + 14.0), Align2::LEFT_CENTER, t.param_label(target), FontId::proportional(11.0), theme::text());
                    if let Some(param) = t.param(target) {
                        let v = t.live_value(target, session.transport.playhead).unwrap_or(param.value);
                        p.text(pos2(left + 20.0, rect.top() + 30.0), Align2::LEFT_CENTER, param.format(v), FontId::monospace(10.0), theme::text_dim());
                    }
                    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0_f32, theme::separator()));
                }
            }
        }
        if let Some((track, lane)) = remove_lane
            && let Some(t) = project.track_mut(track)
        {
            t.automation.remove(lane);
            session.selection.lane = None;
        }
        if let Some(action) = group_action {
            apply_group_action(project, session, action);
        }
        if let Some(id) = link_track {
            let clips: Vec<Uid> = project.track(id).map_or(Vec::new(), |t| t.clips.iter().map(|c| c.id).collect());
            match project.link_clips(&clips) {
                0 => session.status = Some(("No identical clips on this track".into(), std::time::Instant::now())),
                n => session.action_label = Some(format!("Link {n} Clips")),
            }
        }
        if let Some(payload) = egui::DragAndDrop::payload::<TrackDrag>(ui.ctx())
            && let Some(pos) = ui.input(|i| i.pointer.hover_pos())
            && area.contains(pos)
        {
            let returned = payload.0.iter().any(|id| project.track(*id).is_some_and(|t| t.is_return));
            let target = Self::track_drop(project, rows, pos, returned);
            let painter = ui.painter_at(area);
            match target.highlight {
                Some(r) => {
                    painter.rect_stroke(r, 0.0, Stroke::new(2.0_f32, theme::accent()), StrokeKind::Inside);
                    painter.rect_filled(r, 0.0, theme::accent().gamma_multiply(0.08));
                }
                None => {
                    let indent = target.parent.and_then(|p| project.track_index(p)).map_or(0.0, |i| (project.depth(i) + 1) as f32 * INDENT);
                    let x0 = area.left() + indent;
                    painter.line_segment([pos2(x0, target.line), pos2(area.right(), target.line)], Stroke::new(2.0_f32, theme::accent()));
                    painter.circle_filled(pos2(x0 + 3.0, target.line), 3.5, theme::accent());
                }
            }
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            if ui.input(|i| i.pointer.any_released()) {
                let ids = payload.0.clone();
                egui::DragAndDrop::clear_payload(ui.ctx());
                if project.move_tracks(&ids, target.before, target.parent) {
                    session.action_label = Some(if returned { "Move Return".into() } else if target.highlight.is_some() { "Move to Group".into() } else { format!("Move Track{}", if ids.len() == 1 { "" } else { "s" }) });
                }
            }
        }
        ui.painter().line_segment([area.right_top(), area.right_bottom()], Stroke::new(1.0_f32, theme::separator()));
    }

    /// Where a track dropped at `pos` goes among the tracks, or a return (`returned`) among those.
    fn track_drop(project: &Project, rows: &[Row], pos: Pos2, returned: bool) -> TrackDrop {
        let tracks: Vec<(usize, Rect)> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Track { index, rect } if !returned => Some((*index, *rect)),
                Row::Bus { index: Some(index), rect } if returned => Some((*index, *rect)),
                _ => None,
            })
            .collect();
        let span = |index: usize| -> Rect {
            let mut r = tracks.iter().find(|t| t.0 == index).map_or(Rect::NOTHING, |t| t.1);
            for row in rows {
                if let Row::Lane { track, rect, .. } = row
                    && *track == project.tracks[index].id
                {
                    r = r.union(*rect);
                }
            }
            r
        };
        let Some(&(index, rect)) = tracks.iter().find(|(i, _)| span(*i).y_range().contains(pos.y)) else {
            let line = tracks.last().map_or(pos.y, |t| span(t.0).bottom());
            return TrackDrop { before: None, parent: None, highlight: None, line };
        };
        let track = &project.tracks[index];
        let full = span(index);
        if track.group && pos.y > rect.top() + rect.height() * 0.3 && pos.y < rect.bottom() - rect.height() * 0.2 {
            return TrackDrop { before: None, parent: Some(track.id), highlight: Some(rect), line: rect.center().y };
        }
        if pos.y < rect.center().y {
            return TrackDrop { before: Some(track.id), parent: track.parent, highlight: None, line: rect.top() };
        }
        if track.group && !track.collapsed {
            let first = project.tracks.get(index + 1).filter(|t| t.parent == Some(track.id)).map(|t| t.id);
            return TrackDrop { before: first, parent: Some(track.id), highlight: None, line: full.bottom() };
        }
        let end = project.block_end(index);
        let before = project.tracks.get(end).filter(|t| t.parent == track.parent).map(|t| t.id);
        let line = if track.group { span(index).bottom().max(rows.iter().filter(|r| r.track().is_some_and(|t| (index..end).contains(&t))).map(|r| r.rect().bottom()).fold(full.bottom(), f32::max)) } else { full.bottom() };
        TrackDrop { before, parent: track.parent, highlight: None, line }
    }

    #[allow(clippy::too_many_arguments)]
    fn dropped_files(&mut self, ui: &mut Ui, content: Rect, rows: &[Row], project: &mut Project, session: &mut Session, video: &mut MediaCache) {
        let (hovering, dropped, pos) = ui.input(|i| {
            (
                !i.raw.hovered_files.is_empty(),
                i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect::<Vec<_>>(),
                i.pointer.latest_pos(),
            )
        });
        // What is over it (a Sampler's window) takes those dropped there itself.
        let Some(pos) = pos.filter(|p| content.contains(*p) && ui.ctx().layer_id_at(*p).is_none_or(|layer| layer == ui.layer_id())) else { return };
        let track = Self::row_at(rows, pos.y).and_then(|r| r.track());
        if hovering {
            let r = match track {
                Some(t) => rows.iter().find(|r| matches!(r, Row::Track { index, .. } if *index == t)).map(|r| r.rect()),
                None => None,
            };
            if let Some(r) = r {
                ui.painter_at(content).rect_filled(r, 0.0, theme::accent().gamma_multiply(0.12));
            }
        }
        if dropped.is_empty() {
            return;
        }
        dropped.iter().for_each(|path| crate::sandbox::keep(path));
        let mut start = session.grid.snap(self.axis.px_per_beat).floor(self.axis.beat(pos.x), keymap::active(ui, Action::SnapBypass)).max(0.0);
        let mut track = track;
        session.selection.clips.clear();
        for path in dropped {
            match super::media::import_file(project, video, track, start, &path) {
                Ok(id) => {
                    super::media::queue_auto_stretch(project, session, id);
                    session.selection.clips.insert(id);
                    track = project.clip_track(id).and_then(|t| project.track_index(t.id));
                    start = project.clip(id).map_or(start, |c| c.end());
                }
                Err(e) => session.status = Some((e, std::time::Instant::now())),
            }
        }
        session.selection.track = track.map(|t| project.tracks[t].id);
        session.action_label = Some("Import Media".into());
    }

    fn map(&mut self, ui: &mut Ui, rect: Rect, corner: Rect, content: Rect, project: &Project, session: &mut Session) {
        widgets::lane_name(ui, ui.id().with("overview"), corner, None, "Overview");
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::panel_dark());
        painter.hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0_f32, theme::separator()));
        let inner = Rect::from_min_max(pos2(rect.left(), rect.top() + 3.0), pos2(rect.right(), rect.bottom() - 2.0));
        let (view_a, view_b) = self.axis.visible(content);
        let total = (project.end_beat().max(view_b).max(16.0) * 1.02).max(1.0);
        let bx = |b: f64| inner.left() + (b / total) as f32 * inner.width();
        let content_h = self.total_height(project).max(content.height()).max(1.0);
        let sy = inner.height() / content_h;
        let mut y = inner.top();
        // Where the others are in the song: a mark on the track, at the beat they point at.
        let people: Vec<(Color32, Uid, f64)> = session.people.in_the_song(project).collect();
        let mut marks = Vec::new();
        for (index, track) in project.tracks.iter().enumerate() {
            marks.extend(people.iter().filter(|p| p.1 == track.id).map(|p| (p.0, bx(p.2), y)));
            if project.hidden(index) {
                continue;
            }
            let h = self.track_height(track) * sy;
            for clip in &track.clips {
                let r = Rect::from_min_max(pos2(bx(clip.start), y), pos2(bx(clip.end()).max(bx(clip.start) + 1.0), y + h.max(1.0)));
                let color = clip.tint(track.color);
                painter.rect_filled(r, 0.0, if clip.muted { color.gamma_multiply(0.35) } else { color.gamma_multiply(0.85) });
            }
            y += (self.track_height(track) + self.shown_lanes(track) as f32 * LANE_H) * sy;
        }
        for (color, x, y) in marks {
            painter.vline(x.round() + 0.5, inner.y_range(), Stroke::new(1.0_f32, color.gamma_multiply(0.5)));
            painter.circle_filled(pos2(x, (y + 2.0).clamp(inner.top() + 3.0, inner.bottom() - 3.0)), 3.0, color);
        }
        if session.transport.looping {
            let (a, b) = project.loop_range;
            painter.rect_filled(Rect::from_min_max(pos2(bx(a), rect.top() + 1.0), pos2(bx(b), rect.top() + 3.0)), 0.0, theme::accent().gamma_multiply(0.8));
        }
        let px = bx(session.transport.playhead).round() + 0.5;
        painter.line_segment([pos2(px, inner.top()), pos2(px, inner.bottom())], Stroke::new(1.0_f32, theme::playhead().gamma_multiply(0.8)));
        let top = (inner.top() + self.scroll_y * sy).min(inner.bottom());
        let view = Rect::from_min_max(
            pos2(bx(view_a).max(inner.left()), top),
            pos2(bx(view_b).min(inner.right()).max(bx(view_a) + 4.0), (top + content.height() * sy).min(inner.bottom())),
        );
        painter.rect_filled(view, 0.0, Color32::from_white_alpha(14));
        painter.rect_stroke(view, 0.0, Stroke::new(1.0_f32, Color32::from_white_alpha(140)), StrokeKind::Inside);

        let response = ui.interact(rect, ui.id().with("overview"), Sense::click_and_drag());
        super::widgets::name_area(&response, "Overview");
        let beat_at = |x: f32| ((x - inner.left()) / inner.width()) as f64 * total;
        if let Some(pos) = response.interact_pointer_pos()
            && (response.drag_started_by(egui::PointerButton::Primary) || response.clicked())
        {
            self.map_grab = Some(if view.contains(pos) {
                (beat_at(pos.x) - view_a, (pos.y - view.top()) / sy)
            } else {
                ((view_b - view_a) / 2.0, content.height() / 2.0)
            });
        }
        if let (Some((grab_beat, grab_y)), Some(pos)) = (self.map_grab, response.interact_pointer_pos())
            && (response.dragged_by(egui::PointerButton::Primary) || response.clicked())
        {
            self.axis.scroll = (beat_at(pos.x) - grab_beat).max(0.0);
            self.scroll_y = ((pos.y - inner.top()) / sy - grab_y).max(0.0);
            if session.transport.playing {
                session.transport.follow = false;
            }
        }
        if response.drag_stopped() || response.clicked() {
            self.map_grab = None;
        }
        if response.double_clicked() {
            let span = project.end_beat().max(4.0) * 1.05;
            self.axis.px_per_beat = (content.width() / span as f32).clamp(TimeAxis::MIN_ZOOM, TimeAxis::MAX_ZOOM);
            self.axis.scroll = 0.0;
            self.scroll_y = 0.0;
        }
        if self.map_grab.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if response.hover_pos().is_some_and(|p| view.contains(p)) {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        response.on_hover_text("Overview · drag to navigate · double-click to show the whole song");
    }

    /// The arranger's shortcuts, once all else that is in sight had its own: with a clip clicked, the editor
    /// it is open in goes first (see `Focus::Clip`).
    pub fn keys(&mut self, ctx: &egui::Context, project: &mut Project, session: &mut Session) {
        if !std::mem::take(&mut self.shown) || !session.focus.arranges() || ctx.wants_keyboard_input() {
            return;
        }
        let ids: Vec<Uid> = session.selection.clips.iter().copied().collect();
        let pressed = |action| ctx.input_mut(|i| keymap::pressed(i, action));
        let (ungroup, group) = (pressed(Action::Ungroup), pressed(Action::Group));
        for (action, bounce) in [(Action::BouncePostFx, Bounce::PostFx), (Action::Bounce, Bounce::PreFx)] {
            if pressed(action) {
                session.bounce_request = Some(bounce);
            }
        }
        if pressed(Action::Reverse) {
            let targets: Vec<Uid> = match session.selection.time {
                Some(t) => project.clips_in_range(t.start, t.end, &session.selection.time_tracks.iter().copied().collect::<Vec<_>>()),
                None => ids.clone(),
            };
            if let Some(label) = crate::ops::reverse(project, &mut session.selection, &targets, crate::model::View::Song) {
                session.action_label = Some(label.into());
            }
        }
        if pressed(Action::Copy)
            && let Some(board) = crate::ops::copy(project, &session.selection)
        {
            session.status = Some((format!("Copied {}", board.describe()), std::time::Instant::now()));
            session.keep_clips(board);
        }
        if pressed(Action::Cut)
            && let Some(board) = crate::ops::cut(project, &mut session.selection)
        {
            session.keep_clips(board);
            session.action_label = Some("Cut".into());
            return;
        }
        if pressed(Action::Paste)
            && let Some(board) = session.clipboard.clone()
        {
            if !board.lanes.is_empty() {
                let at = session.selection.time.map_or(session.transport.playhead, |t| t.start);
                if crate::ops::paste_lanes(project, &mut session.selection, &board, at) {
                    session.action_label = Some("Paste Automation".into());
                } else {
                    session.status = Some(("Click an automation lane to paste into".into(), std::time::Instant::now()));
                }
                return;
            }
            if let Some(top) = project.tracks.iter().map(|t| t.id).find(|t| session.selection.time.is_some() && session.selection.time_tracks.contains(t)) {
                session.selection.track = Some(top);
            }
            let at = session.selection.time.map_or(session.transport.playhead, |t| t.start);
            if !crate::ops::paste(project, &mut session.selection, &board, at).is_empty() {
                session.transport.locate(at + board.length);
                session.action_label = Some("Paste".into());
            }
            return;
        }
        if group {
            let chosen = session.selection.selected_tracks();
            let mut tracks: Vec<Uid> = if chosen.len() > 1 { chosen } else { ids.iter().filter_map(|c| project.clip_track(*c).map(|t| t.id)).collect() };
            if tracks.is_empty() {
                tracks.extend(session.selection.track);
            }
            if !tracks.is_empty() {
                apply_group_action(project, session, GroupAction::Group(tracks));
            }
        }
        if ungroup
            && let Some(id) = session.selection.track.filter(|t| project.track(*t).is_some_and(|t| t.group))
        {
            apply_group_action(project, session, GroupAction::Ungroup(id));
        }
        if pressed(Action::ExpandAutomation) {
            match crate::ops::expand_automation(project, &mut session.show_automation, None) {
                Some(open) => session.action_label = Some(if open { "Expand All Automation" } else { "Collapse All Automation" }.into()),
                None => session.status = Some(("No track has automation lanes yet".into(), std::time::Instant::now())),
            }
        }
        let (delete, duplicate, all, escape, mute, split, loop_range, join) = (
            pressed(Action::ClipDelete),
            pressed(Action::ClipDuplicate),
            pressed(Action::ClipSelectAll),
            pressed(Action::ClipDeselect),
            pressed(Action::ClipMute),
            pressed(Action::Split),
            pressed(Action::LoopSelection),
            pressed(Action::Join),
        );
        if let Some(time) = session.selection.time {
            let label = if delete {
                crate::ops::delete_time(project, &mut session.selection)
            } else if duplicate {
                crate::ops::duplicate_time(project, &mut session.selection)
            } else if split {
                crate::ops::split_time(project, &mut session.selection)
            } else {
                None
            };
            if let Some(label) = label {
                session.action_label = Some(label.into());
            }
            if join {
                match crate::ops::join_time(project, session) {
                    Ok(label) => session.action_label = label.map(Into::into),
                    Err(why) => session.status = Some((format!("Can't join: {why}"), std::time::Instant::now())),
                }
            }
            if loop_range {
                project.loop_range = (time.start, time.end);
                session.transport.looping = true;
            }
            if escape {
                session.selection.time = None;
            }
            return;
        }
        if split
            && let Some(label) = crate::ops::split_at_playhead(project, &mut session.selection, session.transport.playhead)
        {
            session.action_label = Some(label.into());
        }
        if delete && !ids.is_empty() {
            project.remove_clips(&ids);
            session.selection.prune(project);
        }
        if pressed(Action::LinkClips) && ids.len() > 1 {
            match project.link_clips(&ids) {
                0 => session.status = Some(("None of the selected clips are identical".into(), std::time::Instant::now())),
                n => session.action_label = Some(format!("Link {n} Clips")),
            }
        }
        if pressed(Action::UnlinkClips) && project.unlink_clips(&ids) > 0 {
            session.action_label = Some("Unlink Clips".into());
        }
        if duplicate && !ids.is_empty() {
            session.selection.clips = project.duplicate_clips(&ids).into_iter().collect();
        } else if duplicate && session.selection.track.is_some() {
            session.duplicate_tracks = session.selection.selected_tracks();
        }
        if all {
            session.selection.clips = project.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id)).collect();
        }
        if escape {
            session.selection.clips.clear();
        }
        if mute {
            for id in &ids {
                if let Some(c) = project.clip_mut(*id) {
                    c.muted = !c.muted;
                }
            }
        }
    }
}
