use std::collections::BTreeSet;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Key, Painter, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, pos2, vec2,
};

use super::automation::lane_editor;
use super::axis::{self, TimeAxis};
use super::{theme, widgets};
use crate::model::{Clip, ClipContent, ClipKind, ParamTarget, Project, Uid};
use crate::session::{Focus, Session};

const HEADER_W: f32 = 210.0;
const RULER_H: f32 = 26.0;
const LANE_H: f32 = 52.0;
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
    },
    Resize {
        clip: Uid,
        edge: Edge,
        start: f64,
        length: f64,
        offset: f64,
    },
    Marquee {
        origin: Pos2,
        base: BTreeSet<Uid>,
    },
    Seek,
    Loop {
        anchor: f64,
    },
}

#[derive(Clone, Copy)]
enum ContextTarget {
    Clip(Uid),
    Empty { track: Option<usize>, beat: f64 },
}

#[derive(Clone, Copy)]
enum Row {
    Track { index: usize, rect: Rect },
    Lane { track: usize, lane: usize, rect: Rect },
}

impl Row {
    fn rect(&self) -> Rect {
        match self {
            Row::Track { rect, .. } | Row::Lane { rect, .. } => *rect,
        }
    }

    fn track(&self) -> usize {
        match self {
            Row::Track { index, .. } => *index,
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
}

impl Default for Arranger {
    fn default() -> Self {
        Self {
            axis: TimeAxis::new(28.0),
            scroll_y: 0.0,
            drag: Drag::None,
            context: None,
            content_rect: Rect::NOTHING,
        }
    }
}

fn clip_rect(axis: &TimeAxis, row: Rect, clip: &Clip) -> Rect {
    Rect::from_min_max(
        pos2(axis.x(clip.start), row.top() + 1.0),
        pos2(axis.x(clip.end()), row.bottom() - 1.0),
    )
}

pub fn paint_clip(painter: &Painter, rect: Rect, clip: &Clip, axis: &TimeAxis, selected: bool) {
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(rect.expand(1.0)));
    let body = theme::clip_body(clip.color, selected, clip.muted);
    painter.rect_filled(rect, 3.0, body);
    let head = Rect::from_min_max(
        rect.min,
        pos2(rect.right(), (rect.top() + CLIP_HEADER).min(rect.bottom())),
    );
    let head_color = if clip.muted {
        clip.color.gamma_multiply(0.4)
    } else {
        clip.color
    };
    painter.rect_filled(
        head,
        egui::CornerRadius {
            nw: 3,
            ne: 3,
            sw: 0,
            se: 0,
        },
        head_color,
    );
    let label = match clip.kind() {
        ClipKind::Midi => clip.name.clone(),
        kind => format!("{} · {}", kind.label(), clip.name),
    };
    painter.with_clip_rect(head.intersect(painter.clip_rect())).text(
        pos2(head.left() + 4.0, head.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(10.5),
        theme::contrast_text(head_color),
    );
    let content = Rect::from_min_max(pos2(rect.left(), head.bottom()), rect.max).shrink2(vec2(0.0, 2.0));
    if content.height() > 4.0 {
        let ink = Color32::from_rgb(
            (clip.color.r() as u16 * 3 / 4 + 64) as u8,
            (clip.color.g() as u16 * 3 / 4 + 64) as u8,
            (clip.color.b() as u16 * 3 / 4 + 64) as u8,
        );
        let ink = if clip.muted { ink.gamma_multiply(0.4) } else { ink };
        match &clip.content {
            ClipContent::Midi(midi) => {
                let lo = midi.notes.iter().map(|n| n.pitch).min().unwrap_or(60);
                let hi = midi.notes.iter().map(|n| n.pitch).max().unwrap_or(60);
                let span = (hi - lo).max(11) as f32 + 1.0;
                let note_h = (content.height() / span).clamp(1.0, 6.0);
                for note in &midi.notes {
                    let s = note.start - clip.offset;
                    let e = (note.end() - clip.offset).min(clip.length);
                    if e <= 0.0 || s >= clip.length {
                        continue;
                    }
                    let x0 = axis.x(clip.start + s.max(0.0));
                    let x1 = axis.x(clip.start + e).max(x0 + 1.0);
                    let frac = (note.pitch - lo) as f32 / span;
                    let y = content.bottom() - frac * content.height() - note_h;
                    painter.rect_filled(
                        Rect::from_min_size(pos2(x0, y), vec2(x1 - x0, note_h)),
                        0.0,
                        ink,
                    );
                }
            }
            ClipContent::Audio(media) => {
                painter.line_segment(
                    [
                        pos2(content.left(), content.center().y),
                        pos2(content.right(), content.center().y),
                    ],
                    Stroke::new(1.0, ink.gamma_multiply(0.6)),
                );
                media_label(&painter, content, media.path.as_deref(), ink);
            }
            ClipContent::Video(media) => {
                let frame_w = (content.height() * 16.0 / 9.0).max(8.0);
                let mut x = content.left();
                let mut alt = false;
                while x < content.right() {
                    let f = Rect::from_min_max(
                        pos2(x + 1.0, content.top() + 3.0),
                        pos2((x + frame_w - 1.0).min(content.right()), content.bottom() - 3.0),
                    );
                    painter.rect_filled(f, 1.0, if alt { body.gamma_multiply(0.8) } else { body.gamma_multiply(1.3) });
                    alt = !alt;
                    x += frame_w;
                }
                media_label(&painter, content, media.path.as_deref(), ink);
            }
        }
    }
    if selected {
        painter.rect_stroke(rect, 3.0, Stroke::new(1.0, theme::SELECT), StrokeKind::Inside);
    } else {
        painter.rect_stroke(rect, 3.0, Stroke::new(1.0, theme::SEPARATOR), StrokeKind::Inside);
    }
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
    fn rows(&self, project: &Project, content: Rect) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut y = content.top() - self.scroll_y;
        for (index, track) in project.tracks.iter().enumerate() {
            let rect = Rect::from_min_size(pos2(content.left(), y), vec2(content.width(), track.height));
            rows.push(Row::Track { index, rect });
            y += track.height;
            if track.automation_open {
                for lane in 0..track.automation.len() {
                    let rect = Rect::from_min_size(pos2(content.left(), y), vec2(content.width(), LANE_H));
                    rows.push(Row::Lane { track: index, lane, rect });
                    y += LANE_H;
                }
            }
        }
        rows
    }

    fn row_at(rows: &[Row], y: f32) -> Option<Row> {
        rows.iter().copied().find(|r| r.rect().y_range().contains(y))
    }

    fn track_at_clamped(rows: &[Row], y: f32) -> usize {
        if let Some(row) = Self::row_at(rows, y) {
            return row.track();
        }
        match rows.first() {
            Some(first) if y < first.rect().top() => 0,
            _ => rows.last().map_or(0, |r| r.track()),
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

    pub fn show(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let ruler = Rect::from_min_max(pos2(full.left() + HEADER_W, full.top()), pos2(full.right(), full.top() + RULER_H));
        let headers = Rect::from_min_max(pos2(full.left(), ruler.bottom()), pos2(ruler.left(), full.bottom()));
        let content = Rect::from_min_max(pos2(ruler.left(), ruler.bottom()), full.right_bottom());
        let corner = Rect::from_min_max(full.min, pos2(ruler.left(), ruler.bottom()));
        self.content_rect = content;
        self.axis.left = content.left();

        axis::wheel(ui, full, &mut self.axis, &mut self.scroll_y);
        let total: f32 = project.tracks.iter().map(|t| t.total_height(LANE_H)).sum();
        self.scroll_y = self.scroll_y.clamp(0.0, (total + 80.0 - content.height()).max(0.0));

        let transport = &session.transport;
        if transport.playing && transport.follow && !matches!(self.drag, Drag::Seek) {
            self.axis.follow(content, transport.playhead);
        }

        let rows = self.rows(project, content);
        let bypass = ui.input(|i| i.modifiers.alt);

        self.ruler(ui, ruler, project, session, bypass);
        self.content(ui, content, &rows, project, session, bypass);
        self.lanes(ui, content, &rows, project, session);
        self.headers(ui, headers, &rows, project, session);

        let painter = ui.painter_at(corner);
        painter.rect_filled(corner, 0.0, theme::HEADER);
        painter.line_segment([corner.left_bottom(), corner.right_bottom()], Stroke::new(1.0, theme::SEPARATOR));
        let mut corner_ui = ui.new_child(UiBuilder::new().max_rect(corner.shrink2(vec2(8.0, 3.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        if corner_ui.button("+ Track").clicked() {
            let n = project.tracks.len() + 1;
            let id = project.add_track(format!("Track {n}"));
            session.selection.track = Some(id);
        }
        corner_ui.label(egui::RichText::new(format!("{} tracks", project.tracks.len())).color(theme::TEXT_DIM).size(10.5));

        let painter = ui.painter_at(content.union(ruler));
        axis::draw_playhead(&painter, content, &self.axis, session.transport.playhead);
        axis::draw_playhead_marker(&painter, ruler, &self.axis, session.transport.playhead);
        painter.line_segment([pos2(content.left(), ruler.top()), pos2(content.left(), full.bottom())], Stroke::new(1.0, theme::SEPARATOR));

        if session.focus == Focus::Arranger && !ui.ctx().wants_keyboard_input() {
            self.keys(ui, project, session);
        }
    }

    fn ruler(&mut self, ui: &mut Ui, rect: Rect, project: &mut Project, session: &mut Session, bypass: bool) {
        let response = ui.interact(rect, ui.id().with("ruler"), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        axis::draw_ruler(&painter, rect, &self.axis, project.beats_per_bar, Some(project.loop_range), session.transport.looping);
        let in_loop_strip = |y: f32| y < rect.top() + 9.0;
        let snap = session.snap;

        if response.drag_started()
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
            if response.clicked() {
                if in_loop_strip(pos.y) {
                    session.transport.looping = !session.transport.looping;
                } else {
                    session.transport.seek(beat);
                }
            }
        }
        if response.drag_stopped() {
            self.drag = Drag::None;
        }
    }

    fn content(&mut self, ui: &mut Ui, rect: Rect, rows: &[Row], project: &mut Project, session: &mut Session, bypass: bool) {
        let response = ui.interact(rect, ui.id().with("content"), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::BG);
        for row in rows {
            if let Row::Track { index, rect: r } = row {
                let selected = session.selection.track == Some(project.tracks[*index].id);
                let fill = if selected {
                    theme::ROW_SELECTED
                } else if index % 2 == 0 {
                    theme::ROW
                } else {
                    theme::ROW_ALT
                };
                painter.rect_filled(*r, 0.0, fill);
            }
        }
        axis::draw_grid(&painter, rect, &self.axis, project.beats_per_bar);
        let (a, b) = project.loop_range;
        if session.transport.looping {
            painter.rect_filled(
                Rect::from_x_y_ranges(self.axis.x(a)..=self.axis.x(b), rect.y_range()),
                0.0,
                theme::ACCENT.gamma_multiply(0.04),
            );
        }
        for row in rows {
            painter.line_segment([pos2(rect.left(), row.rect().bottom()), pos2(rect.right(), row.rect().bottom())], Stroke::new(1.0, theme::SEPARATOR));
        }

        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        if response.is_pointer_button_down_on() || response.clicked() || response.secondary_clicked() {
            session.focus = Focus::Arranger;
        }

        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let shift = ui.input(|i| i.modifiers.shift);
            let copy = ui.input(|i| i.modifiers.command);
            self.drag = match self.hit_clip(project, rows, origin) {
                Some((id, edge)) => {
                    if !session.selection.clips.contains(&id) {
                        session.selection.select_clip(id, shift);
                    }
                    session.selection.track = project.clip_track(id).map(|t| t.id);
                    match edge {
                        Edge::Body => {
                            if copy {
                                let ids: Vec<Uid> = session.selection.clips.iter().copied().collect();
                                for id in ids {
                                    if let Some((t, c)) = project.locate_clip(id) {
                                        let mut dup = project.tracks[t].clips[c].clone();
                                        dup.id = project.new_id();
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
                            Drag::Move {
                                anchor_beat: self.axis.beat(origin.x),
                                anchor_track: Self::track_at_clamped(rows, origin.y),
                                primary: id,
                                items,
                            }
                        }
                        edge => {
                            let clip = project.clip(id).unwrap();
                            Drag::Resize { clip: id, edge, start: clip.start, length: clip.length, offset: clip.offset }
                        }
                    }
                }
                None => Drag::Marquee {
                    origin,
                    base: if shift { session.selection.clips.clone() } else { BTreeSet::new() },
                },
            };
        }

        if response.dragged()
            && let Some(pos) = pointer
        {
            let snap = session.snap;
            match &self.drag {
                Drag::Move { anchor_beat, anchor_track, primary, items } => {
                    let primary_start = items.iter().find(|i| i.0 == *primary).map_or(0.0, |i| i.2);
                    let min_start = items.iter().map(|i| i.2).fold(f64::MAX, f64::min);
                    let target = snap.apply(primary_start + self.axis.beat(pos.x) - anchor_beat, bypass);
                    let delta = (target - primary_start).max(-min_start);
                    let n = project.tracks.len() as isize;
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
                Drag::Resize { clip, edge, start, length, offset } => {
                    let beat = snap.apply(self.axis.beat(pos.x), bypass);
                    let min = snap.min_length();
                    let end = start + length;
                    if let Some(c) = project.clip_mut(*clip) {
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
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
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
                _ => {}
            }
        }
        if response.drag_stopped() {
            self.drag = Drag::None;
        }

        if response.clicked()
            && let Some(pos) = pointer
        {
            let shift = ui.input(|i| i.modifiers.shift);
            match self.hit_clip(project, rows, pos) {
                Some((id, _)) => {
                    session.selection.select_clip(id, shift);
                    session.selection.track = project.clip_track(id).map(|t| t.id);
                    if session.selection.detail_clip.is_some() {
                        session.selection.detail_clip = Some(id);
                    }
                }
                None => {
                    if !shift {
                        session.selection.clips.clear();
                    }
                    session.selection.track = Self::row_at(rows, pos.y).map(|r| project.tracks[r.track()].id);
                }
            }
        }

        if response.double_clicked()
            && let Some(pos) = pointer
        {
            match self.hit_clip(project, rows, pos) {
                Some((id, _)) => session.open_clip(project, id),
                None => match Self::row_at(rows, pos.y) {
                    Some(Row::Track { index, .. }) => {
                        let start = session.snap.floor(self.axis.beat(pos.x), bypass).max(0.0);
                        let clip = project.new_clip(ClipKind::Midi, start, project.beats_per_bar as f64);
                        let id = clip.id;
                        project.tracks[index].clips.push(clip);
                        session.selection.select_clip(id, false);
                        session.open_clip(project, id);
                    }
                    Some(_) => {}
                    None => {
                        let n = project.tracks.len() + 1;
                        let id = project.add_track(format!("Track {n}"));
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
                    track: Self::row_at(rows, pos.y).map(|r| r.track()),
                    beat: session.snap.floor(self.axis.beat(pos.x), bypass).max(0.0),
                },
            });
        }
        response.context_menu(|ui| self.context_menu(ui, project, session));

        if matches!(self.drag, Drag::None)
            && let Some(pos) = response.hover_pos()
            && let Some((_, edge)) = self.hit_clip(project, rows, pos)
            && edge != Edge::Body
        {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }

        for row in rows {
            if let Row::Track { index, rect: r } = row {
                if !r.intersects(rect) {
                    continue;
                }
                for clip in &project.tracks[*index].clips {
                    let cr = clip_rect(&self.axis, *r, clip);
                    if cr.intersects(rect) {
                        paint_clip(&painter, cr, clip, &self.axis, session.selection.clips.contains(&clip.id));
                    }
                }
            }
        }

        if let Drag::Marquee { origin, .. } = &self.drag
            && let Some(pos) = pointer
        {
            let area = Rect::from_two_pos(*origin, pos);
            painter.rect_filled(area, 0.0, theme::SELECT.gamma_multiply(0.06));
            painter.rect_stroke(area, 0.0, Stroke::new(1.0, theme::SELECT.gamma_multiply(0.5)), StrokeKind::Inside);
        }
    }

    fn context_menu(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session) {
        match self.context {
            Some(ContextTarget::Clip(id)) => {
                let ids: Vec<Uid> = session.selection.clips.iter().copied().collect();
                if ui.button("Open in Editor").clicked() {
                    session.open_clip(project, id);
                    ui.close();
                }
                if ui.button("Duplicate").clicked() {
                    let new = project.duplicate_clips(&ids);
                    session.selection.clips = new.into_iter().collect();
                    ui.close();
                }
                if ui.button("Toggle Mute").clicked() {
                    for id in &ids {
                        if let Some(c) = project.clip_mut(*id) {
                            c.muted = !c.muted;
                        }
                    }
                    ui.close();
                }
                if ui.button("Delete").clicked() {
                    project.remove_clips(&ids);
                    session.selection.prune(project);
                    ui.close();
                }
            }
            Some(ContextTarget::Empty { track, beat }) => {
                if let Some(track) = track {
                    for kind in ClipKind::ALL {
                        if ui.button(format!("New {} Clip", kind.label())).clicked() {
                            let clip = project.new_clip(kind, beat, project.beats_per_bar as f64 * 2.0);
                            let id = clip.id;
                            project.tracks[track].clips.push(clip);
                            session.selection.select_clip(id, false);
                            session.open_clip(project, id);
                            ui.close();
                        }
                    }
                    ui.separator();
                }
                if ui.button("Set Loop Here").clicked() {
                    project.loop_range = (beat, beat + project.beats_per_bar as f64 * 4.0);
                    session.transport.looping = true;
                    ui.close();
                }
                if ui.button("Add Track").clicked() {
                    let n = project.tracks.len() + 1;
                    project.add_track(format!("Track {n}"));
                    ui.close();
                }
            }
            None => {
                ui.close();
            }
        }
    }

    fn lanes(&mut self, ui: &mut Ui, content: Rect, rows: &[Row], project: &mut Project, session: &mut Session) {
        let snap = session.snap;
        for row in rows {
            let Row::Lane { track, lane, rect } = *row else { continue };
            let r = rect.intersect(content);
            if r.height() <= 1.0 {
                continue;
            }
            let t = &mut project.tracks[track];
            let target = t.automation[lane].target;
            let Some(param) = t.param(target).cloned() else { continue };
            let color = t.color;
            let id = ui.id().with(("lane", t.id, lane));
            let lane_rect = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 1.0));
            let mut child = ui.new_child(UiBuilder::new().max_rect(r));
            child.set_clip_rect(r);
            let response = lane_editor(&mut child, lane_rect, id, &mut t.automation[lane], &param, &self.axis, snap, color, project.beats_per_bar);
            if response.clicked() || response.drag_started() {
                session.focus = Focus::Arranger;
                session.selection.lane = Some((project.tracks[track].id, lane));
                session.selection.track = Some(project.tracks[track].id);
            }
            ui.painter_at(content).line_segment([pos2(content.left(), rect.bottom()), pos2(content.right(), rect.bottom())], Stroke::new(1.0, theme::SEPARATOR));
        }
    }

    fn headers(&mut self, ui: &mut Ui, area: Rect, rows: &[Row], project: &mut Project, session: &mut Session) {
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, theme::PANEL);
        let mut remove_track = None;
        let mut remove_lane = None;
        let mut move_track = None;
        for row in rows {
            let rect = Rect::from_min_max(pos2(area.left(), row.rect().top()), pos2(area.right(), row.rect().bottom()));
            if !rect.intersects(area) {
                continue;
            }
            let visible = rect.intersect(area);
            match *row {
                Row::Track { index, .. } => {
                    let count = project.tracks.len();
                    let track = &mut project.tracks[index];
                    let selected = session.selection.track == Some(track.id);
                    let response = ui.interact(visible, ui.id().with(("track_header", track.id)), Sense::click());
                    if response.clicked() {
                        session.selection.track = Some(track.id);
                        session.focus = Focus::Arranger;
                    }
                    if response.double_clicked() {
                        session.selection.track = Some(track.id);
                        session.detail_tab = crate::session::DetailTab::Devices;
                        session.show_detail = true;
                    }
                    response.context_menu(|ui| {
                        if ui.button("Show Volume Automation").clicked() {
                            let lane = track.ensure_lane(ParamTarget::Volume);
                            track.automation_open = true;
                            session.open_lane(track.id, lane);
                            ui.close();
                        }
                        if ui.button("Show Pan Automation").clicked() {
                            let lane = track.ensure_lane(ParamTarget::Pan);
                            track.automation_open = true;
                            session.open_lane(track.id, lane);
                            ui.close();
                        }
                        ui.separator();
                        if ui.add_enabled(index > 0, egui::Button::new("Move Up")).clicked() {
                            move_track = Some((index, index - 1));
                            ui.close();
                        }
                        if ui.add_enabled(index + 1 < count, egui::Button::new("Move Down")).clicked() {
                            move_track = Some((index, index + 1));
                            ui.close();
                        }
                        if ui.button("Delete Track").clicked() {
                            remove_track = Some(index);
                            ui.close();
                        }
                    });
                    let p = ui.painter_at(visible);
                    p.rect_filled(rect, 0.0, if selected { theme::ROW_SELECTED } else { theme::PANEL });
                    p.rect_filled(Rect::from_min_size(rect.min, vec2(4.0, rect.height())), 0.0, track.color);
                    p.text(
                        pos2(rect.left() + 12.0, rect.top() + 12.0),
                        Align2::LEFT_CENTER,
                        &track.name,
                        FontId::proportional(12.5),
                        if selected { theme::TEXT } else { theme::TEXT.gamma_multiply(0.85) },
                    );
                    let kinds: Vec<&str> = ClipKind::ALL
                        .iter()
                        .filter(|k| track.clips.iter().any(|c| c.kind() == **k))
                        .map(|k| k.label())
                        .collect();
                    if !kinds.is_empty() {
                        p.text(
                            pos2(rect.left() + 12.0, rect.top() + 28.0),
                            Align2::LEFT_CENTER,
                            kinds.join(" · "),
                            FontId::proportional(10.0),
                            theme::TEXT_DIM,
                        );
                    }
                    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, theme::SEPARATOR));
                    let chips = Rect::from_min_size(pos2(rect.right() - 92.0, rect.top() + 4.0), vec2(88.0, 18.0));
                    if chips.intersects(area) {
                        let mut child = ui.new_child(UiBuilder::new().max_rect(chips).layout(egui::Layout::left_to_right(egui::Align::Center)));
                        child.set_clip_rect(visible);
                        child.spacing_mut().item_spacing.x = 3.0;
                        widgets::chip(&mut child, &mut track.mute, "M", theme::MUTE).on_hover_text("Mute");
                        widgets::chip(&mut child, &mut track.solo, "S", theme::SOLO).on_hover_text("Solo");
                        widgets::chip(&mut child, &mut track.arm, "R", theme::ARM).on_hover_text("Record arm");
                        let was = track.automation_open;
                        widgets::chip(&mut child, &mut track.automation_open, "A", theme::ACCENT).on_hover_text("Automation lanes");
                        if track.automation_open && !was && track.automation.is_empty() {
                            track.ensure_lane(ParamTarget::Volume);
                        }
                    }
                }
                Row::Lane { track, lane, .. } => {
                    let t = &project.tracks[track];
                    let target = t.automation[lane].target;
                    let selected = session.selection.lane == Some((t.id, lane));
                    let response = ui.interact(visible, ui.id().with(("lane_header", t.id, lane)), Sense::click());
                    if response.clicked() {
                        session.open_lane(t.id, lane);
                        session.focus = Focus::Arranger;
                    }
                    let tid = t.id;
                    response.context_menu(|ui| {
                        if ui.button("Remove Lane").clicked() {
                            remove_lane = Some((track, lane));
                            ui.close();
                        }
                        if ui.button("Clear Points").clicked() {
                            if let Some(t) = project.track_mut(tid) {
                                t.automation[lane].points.clear();
                            }
                            ui.close();
                        }
                    });
                    let t = &project.tracks[track];
                    let p = ui.painter_at(visible);
                    p.rect_filled(rect, 0.0, if selected { theme::ROW_SELECTED } else { theme::PANEL_DARK });
                    p.rect_filled(Rect::from_min_size(rect.min, vec2(4.0, rect.height())), 0.0, t.color.gamma_multiply(0.5));
                    p.text(pos2(rect.left() + 20.0, rect.top() + 14.0), Align2::LEFT_CENTER, t.param_label(target), FontId::proportional(11.0), theme::TEXT);
                    if let Some(param) = t.param(target) {
                        let v = t.automated_value(target, session.transport.playhead).unwrap_or(param.value);
                        p.text(pos2(rect.left() + 20.0, rect.top() + 30.0), Align2::LEFT_CENTER, param.format(v), FontId::monospace(10.0), theme::TEXT_DIM);
                    }
                    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, theme::SEPARATOR));
                }
            }
        }
        if let Some((track, lane)) = remove_lane {
            project.tracks[track].automation.remove(lane);
            session.selection.lane = None;
        }
        if let Some((a, b)) = move_track {
            project.tracks.swap(a, b);
        }
        if let Some(index) = remove_track {
            project.tracks.remove(index);
            session.selection.prune(project);
        }
        ui.painter().line_segment([area.right_top(), area.right_bottom()], Stroke::new(1.0, theme::SEPARATOR));
    }

    fn keys(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session) {
        let ids: Vec<Uid> = session.selection.clips.iter().copied().collect();
        let (delete, duplicate, all, escape, mute) = ui.input_mut(|i| {
            (
                i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                i.consume_key(egui::Modifiers::COMMAND, Key::D),
                i.consume_key(egui::Modifiers::COMMAND, Key::A),
                i.key_pressed(Key::Escape),
                i.modifiers.is_none() && i.key_pressed(Key::M),
            )
        });
        if delete && !ids.is_empty() {
            project.remove_clips(&ids);
            session.selection.prune(project);
        }
        if duplicate && !ids.is_empty() {
            session.selection.clips = project.duplicate_clips(&ids).into_iter().collect();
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
