use std::collections::BTreeSet;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    pos2, vec2,
};

use super::axis::{self, TimeAxis};
use super::theme;
use crate::model::{ClipContent, MidiData, Note, Project, Uid, fresh_note_id, split_note};
use crate::session::Tool;
use crate::session::{Focus, Session};
use crate::keymap::{self, Action};

const KEY_W: f32 = 56.0;
const RULER_H: f32 = 20.0;
const VELOCITY_H: f32 = 56.0;
const TAKE_H: f32 = 18.0;

#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Body,
    Right,
}

enum Drag {
    None,
    Move {
        anchor_beat: f64,
        anchor_pitch: i32,
        primary: usize,
        items: Vec<(usize, f64, u8)>,
    },
    Resize {
        primary: usize,
        items: Vec<(usize, f64)>,
        start: f64,
    },
    Marquee {
        origin: Pos2,
        base: BTreeSet<usize>,
    },
    Erase,
}

pub struct PianoRoll {
    pub(super) axis: TimeAxis,
    pub(super) scroll_y: f32,
    pub(super) note_h: f32,
    pub(super) panning: bool,
    pub(super) selected: BTreeSet<usize>,
    drag: Drag,
    clip: Option<Uid>,
    last_length: f64,
    swipe: Option<(u32, f64)>,
    uncentered: bool,
    time_anchor: Option<(f64, f32)>,
    slice_hint: Option<(f64, Option<usize>)>,
}

impl Default for PianoRoll {
    fn default() -> Self {
        Self {
            axis: TimeAxis::new(60.0),
            scroll_y: 0.0,
            note_h: 12.0,
            panning: false,
            selected: BTreeSet::new(),
            drag: Drag::None,
            clip: None,
            last_length: 1.0,
            swipe: None,
            uncentered: false,
            time_anchor: None,
            slice_hint: None,
        }
    }
}

fn is_black(pitch: u8) -> bool {
    matches!(pitch % 12, 1 | 3 | 6 | 8 | 10)
}

pub fn note_name(pitch: u8) -> String {
    format!("{}{}", crate::model::NOTE_NAMES[pitch as usize % 12], pitch as i32 / 12 - 2)
}

impl PianoRoll {
    fn pitch_y(&self, grid: Rect, pitch: u8) -> f32 {
        grid.top() - self.scroll_y + (127 - pitch as i32) as f32 * self.note_h
    }

    pub(super) fn y_pitch(&self, grid: Rect, y: f32) -> i32 {
        127 - ((y - grid.top() + self.scroll_y) / self.note_h).floor() as i32
    }

    pub(super) fn note_rect(&self, grid: Rect, note: &Note) -> Rect {
        let y = self.pitch_y(grid, note.pitch);
        Rect::from_min_max(
            pos2(self.axis.x(note.start), y + 1.0),
            pos2(self.axis.x(note.end()).max(self.axis.x(note.start) + 3.0), y + self.note_h),
        )
    }

    fn hit(&self, grid: Rect, notes: &[Note], pos: Pos2) -> Option<(usize, Edge)> {
        notes.iter().enumerate().rev().find_map(|(i, n)| {
            let r = self.note_rect(grid, n);
            if !r.contains(pos) {
                return None;
            }
            let zone = (r.width() / 3.0).min(6.0);
            Some((i, if pos.x >= r.right() - zone { Edge::Right } else { Edge::Body }))
        })
    }

    fn reset_view(&mut self, grid: Rect, notes: &[Note], offset: f64, length: f64) {
        self.selected.clear();
        self.drag = Drag::None;
        self.axis.left = grid.left();
        self.axis.px_per_beat = ((grid.width() - 20.0) / length.max(1.0) as f32).clamp(TimeAxis::MIN_ZOOM, TimeAxis::MAX_ZOOM);
        self.axis.scroll = offset.max(0.0);
        let center = if notes.is_empty() {
            60.0
        } else {
            notes.iter().map(|n| n.pitch as f32).sum::<f32>() / notes.len() as f32
        };
        self.scroll_y = (127.0 - center) * self.note_h - grid.height() / 2.0;
    }

    pub fn show(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, clip_id: Uid) {
        let bars = project.bars();
        let meters = project.meters();
        let playhead = session.transport.playhead;
        let snap = session.snap;
        if let Some(op) = super::time_tools::time_op(ui, session, Action::NoteDelete, Action::NoteDuplicate) {
            super::time_tools::apply(project, session, &[clip_id], op);
        }
        super::time_tools::reverse(ui, project, session, &[clip_id]);
        let track = project.clip_track(clip_id).map(|t| t.id);
        let track_color = project.clip_track(clip_id).map_or(theme::ACCENT, |t| t.color);
        let Some(clip) = project.clip_mut(clip_id) else { return };
        let (clip_start, clip_offset, clip_length, color) = (clip.start, clip.offset, clip.length, clip.tint(track_color));
        let bars = bars.shifted(clip_start - clip_offset);
        let ClipContent::Midi(midi) = &mut clip.content else { return };
        let take_count = midi.takes.len();
        let notes = &mut midi.notes;

        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let ruler = Rect::from_min_max(pos2(full.left() + KEY_W, full.top()), pos2(full.right(), full.top() + RULER_H));
        let velocity = Rect::from_min_max(pos2(ruler.left(), full.bottom() - VELOCITY_H), full.right_bottom());
        let takes_h = if take_count > 0 { (take_count as f32 * TAKE_H + 2.0).min(full.height() * 0.4) } else { 0.0 };
        let takes = Rect::from_min_max(pos2(full.left(), velocity.top() - takes_h), pos2(full.right(), velocity.top()));
        let grid = Rect::from_min_max(pos2(ruler.left(), ruler.bottom()), pos2(full.right(), takes.top() - 1.0));
        let keys = Rect::from_min_max(pos2(full.left(), grid.top()), pos2(grid.left(), grid.bottom()));

        if self.clip != Some(clip_id) {
            self.clip = Some(clip_id);
            self.reset_view(grid, notes, clip_offset, clip_length);
            self.uncentered = notes.is_empty();
        } else if self.uncentered && !notes.is_empty() {
            self.uncentered = false;
            let center = notes.iter().map(|n| n.pitch as f32).sum::<f32>() / notes.len() as f32;
            self.scroll_y = (127.0 - center) * self.note_h - grid.height() / 2.0;
        }
        self.selected = notes
            .iter()
            .enumerate()
            .filter(|(_, n)| session.selection.notes.contains(&n.id))
            .map(|(i, _)| i)
            .collect();
        self.axis.left = grid.left();
        let area = Rect::from_min_max(full.min, grid.max);
        if !axis::alt_zoom(ui, area, grid.top(), &mut self.scroll_y, &mut self.note_h, 4.0, 40.0) {
            axis::wheel(ui, area, &mut self.axis, &mut self.scroll_y);
        }
        axis::middle_pan(ui, full, &mut self.axis, &mut self.scroll_y, &mut self.panning);
        self.scroll_y = self.scroll_y.clamp(0.0, (128.0 * self.note_h - grid.height()).max(0.0));
        self.selected.retain(|i| *i < notes.len());

        let bypass = keymap::active(ui, Action::SnapBypass);
        let response = ui.interact(grid, ui.id().with("piano_grid"), Sense::click_and_drag());
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        if response.is_pointer_button_down_on() || response.clicked() {
            session.focus = Focus::Detail;
        }

        let clicked = response.clicked().then(|| response.interact_pointer_pos()).flatten().map(|p| snap.apply(self.axis.beat(p.x), bypass));
        self.interact(ui, &response, grid, notes, session, bypass);
        super::time_tools::time_drag(ui, &response, &self.axis, session, clip_start - clip_offset, &mut self.time_anchor, &|_, _| track.into_iter().collect());

        let painter = ui.painter_at(grid);
        let origin = clip_start - clip_offset;
        self.paint_rows(&painter, grid, &meters, origin);
        axis::draw_grid(&painter, grid, &self.axis, &bars);
        let outside = Color32::from_black_alpha(90);
        let (vs, ve) = clip.loop_region.unwrap_or((clip_offset, clip_offset + clip_length));
        let (cs, ce) = (self.axis.x(vs), self.axis.x(ve));
        painter.rect_filled(Rect::from_min_max(grid.min, pos2(cs.max(grid.left()), grid.bottom())), 0.0, outside);
        painter.rect_filled(Rect::from_min_max(pos2(ce.min(grid.right()), grid.top()), grid.max), 0.0, outside);

        self.paint_notes(&painter, grid, notes, &|_| color);
        if track.is_some_and(|t| session.selection.time_tracks.contains(&t)) {
            super::time_tools::paint_band(&painter, grid, &self.axis, session.selection.time, origin);
        }
        self.paint_marquee(&painter, pointer);
        let local_playhead = match clip.loop_region {
            Some((a, b)) if b > a => a + (playhead - clip_start + clip_offset - a).rem_euclid(b - a),
            _ => playhead - clip_start + clip_offset,
        };
        if playhead >= clip_start && playhead <= clip_start + clip_length {
            axis::draw_playhead(&painter, grid, &self.axis, local_playhead);
        }

        let painter = ui.painter_at(ruler);
        let range = clip.loop_region.is_none().then_some((clip_offset, clip_offset + clip_length));
        axis::draw_ruler(&painter, ruler, &self.axis, &bars, range, true);
        if axis::loop_bar(ui, ruler, &self.axis, &mut clip.loop_region, snap, ui.id().with(("clip_loop", clip_id))) {
            session.action_label = Some("Clip Loop".into());
        }

        let (view_a, view_b) = self.axis.visible(grid);
        let focus = if playhead - origin >= view_a && playhead - origin <= view_b { playhead } else { view_a + origin };
        let scale = meters[meters.partition_point(|m| m.start <= focus + 1e-9).saturating_sub(1)].scale;
        self.keyboard(ui, keys, grid, scale);
        self.velocity_lane(ui, velocity, notes, &|_| color);
        session.selection.notes = self.selected.iter().filter_map(|i| notes.get(*i)).map(|n| n.id).collect();
        if take_count > 0 && self.takes_panel(ui, takes, midi, color, snap, bypass, (clip_offset, clip_offset + clip_length)) {
            self.selected.clear();
            session.selection.notes.clear();
            session.action_label = Some("Comp Takes".into());
        }

        let painter = ui.painter_at(full);
        let corner = Rect::from_min_max(full.min, pos2(grid.left(), ruler.bottom()));
        painter.rect_filled(corner, 0.0, theme::HEADER);
        if axis::loop_toggle(ui, corner, clip.loop_region.is_some(), ui.id().with(("loop_toggle", clip_id))) {
            clip.loop_region = match clip.loop_region {
                Some(_) => None,
                None => Some((clip_offset, clip_offset + clip_length)),
            };
            session.action_label = Some("Clip Loop".into());
        }
        let vcorner = Rect::from_min_max(pos2(full.left(), velocity.top()), pos2(velocity.left(), full.bottom()));
        painter.rect_filled(vcorner, 0.0, theme::PANEL);
        painter.text(pos2(vcorner.left() + 6.0, vcorner.top() + 10.0), Align2::LEFT_CENTER, "Velocity", FontId::proportional(10.0), theme::TEXT_DIM);
        if let Some(content) = clicked
            && let Some(clip) = project.clip(clip_id)
        {
            session.transport.locate(clip.project_beat(content, playhead).max(0.0));
        }
    }

    pub(super) fn interact(&mut self, ui: &mut Ui, response: &egui::Response, grid: Rect, notes: &mut Vec<Note>, session: &mut Session, bypass: bool) {
        let snap = session.snap;
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        self.slice_hint = None;
        if session.tool == Tool::Slice
            && let Some(pos) = response.hover_pos()
        {
            let hit = self.hit(grid, notes, pos).map(|h| h.0);
            if hit.is_some() || keymap::active(ui, Action::SliceAll) {
                self.slice_hint = Some((snap.apply(self.axis.beat(pos.x), bypass), if keymap::active(ui, Action::SliceAll) { None } else { hit }));
            }
        }
        let tool = session.tool;
        if tool != Tool::Pointer {
            if response.drag_started_by(egui::PointerButton::Primary)
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                let beat = self.axis.beat(origin.x);
                match tool {
                    Tool::Pen if self.hit(grid, notes, origin).is_none() => {
                        let pitch = self.y_pitch(grid, origin.y).clamp(0, 127) as u8;
                        let start = snap.floor(beat, bypass).max(0.0);
                        let mut note = Note::new(pitch, start, snap.min_length(), 0.8);
                        note.id = fresh_note_id(notes);
                        notes.push(note);
                        let index = notes.len() - 1;
                        self.selected = BTreeSet::from([index]);
                        session.action_label = Some("Draw Note".into());
                        self.drag = Drag::Resize {
                            primary: index,
                            items: vec![(index, snap.min_length())],
                            start,
                        };
                    }
                    Tool::Erase => {
                        self.drag = Drag::Erase;
                        if let Some((i, _)) = self.hit(grid, notes, origin) {
                            notes.remove(i);
                            self.selected.clear();
                            session.action_label = Some("Erase Notes".into());
                        }
                    }
                    _ => {}
                }
            }
            if response.clicked()
                && let Some(pos) = pointer
            {
                let beat = self.axis.beat(pos.x);
                let hit = self.hit(grid, notes, pos);
                match (tool, hit) {
                    (Tool::Pen, None) => {
                        let pitch = self.y_pitch(grid, pos.y).clamp(0, 127) as u8;
                        let start = snap.floor(beat, bypass).max(0.0);
                        let mut note = Note::new(pitch, start, self.last_length, 0.8);
                        note.id = fresh_note_id(notes);
                        notes.push(note);
                        self.selected = BTreeSet::from([notes.len() - 1]);
                        session.action_label = Some("Draw Note".into());
                    }
                    (Tool::Pen, Some((i, _))) => self.selected = BTreeSet::from([i]),
                    (Tool::Erase, Some((i, _))) => {
                        notes.remove(i);
                        self.selected.clear();
                        session.action_label = Some("Erase Note".into());
                    }
                    (Tool::Slice, _) if keymap::active(ui, Action::SliceAll) => {
                        let before = notes.len();
                        super::time_tools::split_notes(notes, snap.apply(beat, bypass));
                        if notes.len() > before {
                            self.selected = (before..notes.len()).collect();
                            session.action_label = Some("Slice Notes".into());
                        }
                    }
                    (Tool::Slice, Some((i, _))) => {
                        if let Some(id) = split_note(notes, i, snap.apply(beat, bypass)) {
                            self.selected = notes.iter().enumerate().filter(|(_, n)| n.id == id).map(|(j, _)| j).collect();
                            session.action_label = Some("Slice Note".into());
                        }
                    }
                    _ => {}
                }
            }
        }

        if tool == Tool::Pointer
            && response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let (shift, copy) = (keymap::active(ui, Action::AddToSelection), keymap::active(ui, Action::CopyDrag));
            self.drag = match self.hit(grid, notes, origin) {
                Some((index, edge)) => {
                    if !self.selected.contains(&index) {
                        if !shift {
                            self.selected.clear();
                        }
                        self.selected.insert(index);
                    }
                    match edge {
                        Edge::Body => {
                            if copy {
                                let dups: Vec<Note> = self.selected.iter().map(|i| notes[*i].clone()).collect();
                                for mut dup in dups {
                                    dup.id = fresh_note_id(notes);
                                    notes.push(dup);
                                }
                            }
                            Drag::Move {
                                anchor_beat: self.axis.beat(origin.x),
                                anchor_pitch: self.y_pitch(grid, origin.y),
                                primary: index,
                                items: self.selected.iter().map(|i| (*i, notes[*i].start, notes[*i].pitch)).collect(),
                            }
                        }
                        Edge::Right => Drag::Resize {
                            primary: index,
                            items: self.selected.iter().map(|i| (*i, notes[*i].length)).collect(),
                            start: notes[index].start,
                        },
                    }
                }
                None => Drag::Marquee {
                    origin,
                    base: if shift { self.selected.clone() } else { BTreeSet::new() },
                },
            };
        }

        if response.dragged()
            && let Some(pos) = pointer
        {
            match &self.drag {
                Drag::Move { anchor_beat, anchor_pitch, primary, items } => {
                    let primary_start = items.iter().find(|i| i.0 == *primary).map_or(0.0, |i| i.1);
                    let min_start = items.iter().map(|i| i.1).fold(f64::MAX, f64::min);
                    let target = snap.apply(primary_start + self.axis.beat(pos.x) - anchor_beat, bypass);
                    let delta = (target - primary_start).max(-min_start);
                    let lo = items.iter().map(|i| i.2).min().unwrap_or(0) as i32;
                    let hi = items.iter().map(|i| i.2).max().unwrap_or(0) as i32;
                    let dp = (self.y_pitch(grid, pos.y) - anchor_pitch).clamp(-lo, 127 - hi);
                    for (i, start, pitch) in items {
                        notes[*i].start = start + delta;
                        notes[*i].pitch = (*pitch as i32 + dp) as u8;
                    }
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                }
                Drag::Resize { primary, items, start } => {
                    let min = snap.min_length();
                    let primary_len = items.iter().find(|i| i.0 == *primary).map_or(1.0, |i| i.1);
                    let new_len = (snap.apply(self.axis.beat(pos.x), bypass) - start).max(min);
                    let delta = new_len - primary_len;
                    for (i, len) in items {
                        notes[*i].length = (len + delta).max(min);
                    }
                    self.last_length = new_len;
                    super::cursor::trim(ui.ctx(), true, false);
                }
                Drag::Erase => {
                    if let Some((i, _)) = self.hit(grid, notes, pos) {
                        notes.remove(i);
                        self.selected.clear();
                        session.action_label = Some("Erase Notes".into());
                    }
                }
                Drag::Marquee { origin, base } => {
                    let area = Rect::from_two_pos(*origin, pos);
                    let mut selected = base.clone();
                    for (i, n) in notes.iter().enumerate() {
                        if self.note_rect(grid, n).intersects(area) {
                            selected.insert(i);
                        }
                    }
                    self.selected = selected;
                }
                Drag::None => {}
            }
        }
        if response.drag_stopped() {
            self.drag = Drag::None;
        }

        if tool == Tool::Pointer
            && response.clicked()
            && let Some(pos) = pointer
        {
            let shift = keymap::active(ui, Action::AddToSelection);
            match self.hit(grid, notes, pos) {
                Some((i, _)) => {
                    if shift {
                        if !self.selected.remove(&i) {
                            self.selected.insert(i);
                        }
                    } else {
                        self.selected = BTreeSet::from([i]);
                    }
                    self.last_length = notes[i].length;
                }
                None if !shift => self.selected.clear(),
                None => {}
            }
        }

        if tool == Tool::Pointer
            && response.double_clicked()
            && let Some(pos) = pointer
        {
            match self.hit(grid, notes, pos) {
                Some((i, _)) => {
                    notes.remove(i);
                    self.selected.clear();
                }
                None => {
                    let pitch = self.y_pitch(grid, pos.y).clamp(0, 127) as u8;
                    let start = snap.floor(self.axis.beat(pos.x), bypass).max(0.0);
                    let mut note = Note::new(pitch, start, self.last_length, 0.8);
                    note.id = fresh_note_id(notes);
                    notes.push(note);
                    self.selected = BTreeSet::from([notes.len() - 1]);
                }
            }
        }

        if matches!(self.drag, Drag::None)
            && let Some(pos) = response.hover_pos()
        {
            match tool {
                Tool::Pointer => {
                    if let Some((_, Edge::Right)) = self.hit(grid, notes, pos) {
                        super::cursor::trim(ui.ctx(), true, false);
                    }
                }
                Tool::Time => ui.ctx().set_cursor_icon(CursorIcon::Text),
                Tool::Pen => ui.ctx().set_cursor_icon(CursorIcon::Alias),
                Tool::Erase => ui.ctx().set_cursor_icon(CursorIcon::NoDrop),
                Tool::Slice => ui.ctx().set_cursor_icon(CursorIcon::Cell),
            }
        }

        if session.focus == Focus::Detail && !ui.ctx().wants_keyboard_input() {
            self.keys(ui, notes, snap);
        }

    }

    pub(super) fn paint_rows(&self, painter: &egui::Painter, grid: Rect, meters: &[crate::model::Section], origin: f64) {
        painter.rect_filled(grid, 0.0, theme::BG);
        let lo_pitch = self.y_pitch(grid, grid.bottom()).clamp(0, 127) as u8;
        let hi_pitch = self.y_pitch(grid, grid.top()).clamp(0, 127) as u8;
        let (view_a, view_b) = self.axis.visible(grid);
        for (i, m) in meters.iter().enumerate() {
            let a = (m.start - origin).max(view_a);
            let b = meters.get(i + 1).map_or(view_b, |n| n.start - origin).min(view_b);
            if b <= a {
                continue;
            }
            let (x0, x1) = (self.axis.x(a).max(grid.left()), self.axis.x(b).min(grid.right()));
            for pitch in lo_pitch..=hi_pitch {
                let y = self.pitch_y(grid, pitch);
                let fill = match m.scale {
                    Some(s) if s.is_root(pitch) => theme::SCALE_ROOT,
                    Some(s) if s.contains(pitch) => theme::SCALE_ROW,
                    Some(_) => theme::SCALE_OUT,
                    None if is_black(pitch) => theme::ROW_ALT,
                    None => theme::ROW,
                };
                painter.rect_filled(Rect::from_x_y_ranges(x0..=x1, y..=y + self.note_h), 0.0, fill);
            }
            if i > 0 && m.scale != meters[i - 1].scale && x0 > grid.left() {
                painter.line_segment([pos2(x0, grid.top()), pos2(x0, grid.bottom())], Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.5)));
            }
        }
        for pitch in lo_pitch..=hi_pitch {
            let y = self.pitch_y(grid, pitch);
            let row = Rect::from_min_size(pos2(grid.left(), y), vec2(grid.width(), self.note_h));
            if pitch % 12 == 0 {
                painter.line_segment([row.left_bottom(), row.right_bottom()], Stroke::new(1.0, theme::GRID_BAR));
            } else if pitch % 12 == 5 {
                painter.line_segment([row.left_bottom(), row.right_bottom()], Stroke::new(1.0, theme::GRID_SUB));
            }
        }
    }

    pub(super) fn paint_notes(&self, painter: &egui::Painter, grid: Rect, notes: &[Note], color_of: &dyn Fn(usize) -> Color32) {
        for (i, note) in notes.iter().enumerate() {
            let r = self.note_rect(grid, note);
            if !r.intersects(grid) {
                continue;
            }
            let color = color_of(i);
            let light = Color32::from_rgb(
                (color.r() as u16 / 2 + 120) as u8,
                (color.g() as u16 / 2 + 120) as u8,
                (color.b() as u16 / 2 + 120) as u8,
            );
            let selected = self.selected.contains(&i);
            let base = if selected { light } else { color };
            let fill = base.gamma_multiply(0.45 + 0.55 * note.velocity);
            let fill = Color32::from_rgb(fill.r(), fill.g(), fill.b());
            painter.rect_filled(r, 2.0, fill);
            painter.rect_stroke(
                r,
                2.0,
                Stroke::new(1.0, if selected { theme::SELECT } else { Color32::from_black_alpha(140) }),
                StrokeKind::Inside,
            );
            if r.width() > 28.0 && self.note_h >= 10.0 {
                painter.with_clip_rect(r.intersect(grid)).text(
                    pos2(r.left() + 3.0, r.center().y),
                    Align2::LEFT_CENTER,
                    note_name(note.pitch),
                    FontId::proportional(9.0),
                    theme::contrast_text(fill),
                );
            }
        }
    }

    pub(super) fn paint_marquee(&self, painter: &egui::Painter, pointer: Option<Pos2>) {
        if let Some((beat, note)) = self.slice_hint {
            let x = self.axis.x(beat);
            let clip = painter.clip_rect();
            let (top, bottom) = match note {
                Some(_) => (pointer.map_or(clip.top(), |p| p.y - self.note_h), pointer.map_or(clip.bottom(), |p| p.y + self.note_h)),
                None => (clip.top(), clip.bottom()),
            };
            super::time_tools::paint_slice(painter, x, top, bottom);
        }
        if let Drag::Marquee { origin, .. } = &self.drag
            && let Some(pos) = pointer
        {
            let area = Rect::from_two_pos(*origin, pos);
            painter.rect_filled(area, 0.0, theme::SELECT.gamma_multiply(0.06));
            painter.rect_stroke(area, 0.0, Stroke::new(1.0, theme::SELECT.gamma_multiply(0.5)), StrokeKind::Inside);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn takes_panel(&mut self, ui: &mut Ui, rect: Rect, midi: &mut MidiData, color: Color32, snap: crate::session::Snap, bypass: bool, range: (f64, f64)) -> bool {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::PANEL_DARK);
        painter.line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0, theme::SEPARATOR));
        let count = midi.takes.len();
        let row_h = ((rect.height() - 2.0) / count as f32).min(TAKE_H);
        let lanes = Rect::from_min_max(pos2(rect.left() + KEY_W, rect.top() + 1.0), pos2(rect.right(), rect.top() + 1.0 + row_h * count as f32));
        let row = |i: usize| Rect::from_min_size(pos2(rect.left(), lanes.top() + i as f32 * row_h), vec2(rect.width(), row_h));
        let mut action: Option<(u32, f64, f64)> = None;

        for (i, take) in midi.takes.iter().enumerate() {
            let r = row(i);
            let lane = Rect::from_min_max(pos2(lanes.left(), r.top()), r.max);
            if i % 2 == 1 {
                painter.rect_filled(lane, 0.0, Color32::from_white_alpha(4));
            }
            let segments: Vec<(f64, f64)> = midi.comp.iter().filter(|c| c.take == take.id).map(|c| (c.start, c.end)).collect();
            for &(a, b) in &segments {
                let seg = Rect::from_min_max(pos2(self.axis.x(a).max(lane.left()), lane.top() + 1.0), pos2(self.axis.x(b).min(lane.right()), lane.bottom() - 1.0));
                if seg.width() > 0.0 {
                    painter.rect_filled(seg, 2.0, color.gamma_multiply(0.28));
                    painter.rect_stroke(seg, 2.0, Stroke::new(1.0, color.gamma_multiply(0.8)), StrokeKind::Inside);
                }
            }
            let (lo, hi) = take.notes.iter().fold((127u8, 0u8), |(lo, hi), n| (lo.min(n.pitch), hi.max(n.pitch)));
            let span = (hi.saturating_sub(lo) as f32).max(1.0);
            for n in &take.notes {
                let x0 = self.axis.x(n.start);
                let x1 = self.axis.x(n.end()).max(x0 + 2.0);
                if x1 < lane.left() || x0 > lane.right() {
                    continue;
                }
                let y = lane.bottom() - 3.0 - (n.pitch - lo) as f32 / span * (lane.height() - 6.0);
                painter.line_segment([pos2(x0.max(lane.left()), y), pos2(x1.min(lane.right()), y)], Stroke::new(2.0, theme::TEXT_DIM.gamma_multiply(0.7)));
                for &(a, b) in &segments {
                    let (from, to) = (n.start.max(a), n.end().min(b));
                    if to > from {
                        let (fx, tx) = (self.axis.x(from).max(lane.left()), self.axis.x(to).max(self.axis.x(from) + 2.0).min(lane.right()));
                        painter.line_segment([pos2(fx, y), pos2(tx, y)], Stroke::new(2.0, color));
                    }
                }
            }
            let label = Rect::from_min_max(r.min, pos2(lanes.left(), r.bottom()));
            let used = !segments.is_empty();
            painter.rect_filled(label, 0.0, if used { color.gamma_multiply(0.22) } else { theme::PANEL });
            painter.text(
                pos2(label.left() + 6.0, label.center().y),
                Align2::LEFT_CENTER,
                format!("Take {}", i + 1),
                FontId::proportional(10.0),
                if used { theme::TEXT } else { theme::TEXT_DIM },
            );
            if ui.interact(label, ui.id().with(("take_label", take.id)), Sense::click()).on_hover_text("Use this whole take").clicked() {
                action = Some((take.id, range.0, range.1));
            }
        }

        let response = ui.interact(lanes, ui.id().with("take_lanes"), Sense::click_and_drag());
        let take_under = |y: f32| -> Option<u32> {
            let i = ((y - lanes.top()) / row_h).floor();
            (i >= 0.0).then(|| midi.takes.get(i as usize).map(|t| t.id)).flatten()
        };
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && let Some(take) = take_under(origin.y)
        {
            self.swipe = Some((take, snap.apply(self.axis.beat(origin.x), bypass)));
        }
        if let Some((take, from)) = self.swipe
            && let Some(pos) = response.interact_pointer_pos().or(response.hover_pos())
        {
            let to = snap.apply(self.axis.beat(pos.x), bypass);
            let (a, b) = (from.min(to).max(range.0), from.max(to).min(range.1));
            if let Some(i) = midi.takes.iter().position(|t| t.id == take) {
                let r = row(i);
                let preview = Rect::from_min_max(pos2(self.axis.x(a), r.top()), pos2(self.axis.x(b), r.bottom()));
                painter.rect_filled(preview, 2.0, theme::SELECT.gamma_multiply(0.15));
                painter.rect_stroke(preview, 2.0, Stroke::new(1.0, theme::SELECT), StrokeKind::Inside);
            }
            if response.drag_stopped() {
                self.swipe = None;
                if b > a {
                    action = Some((take, a, b));
                }
            }
        }
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some(take) = take_under(pos.y)
        {
            let beat = self.axis.beat(pos.x);
            let (a, b) = match midi.comp.iter().find(|c| beat >= c.start && beat < c.end) {
                Some(c) => (c.start, c.end),
                None => {
                    let g = match snap {
                        crate::session::Snap::Grid(g) => g,
                        crate::session::Snap::Off => 1.0,
                    };
                    ((beat / g).floor() * g, (beat / g).floor() * g + g)
                }
            };
            action = Some((take, a.max(range.0), b.min(range.1)));
        }
        response.on_hover_text("Drag across a take to comp that range from it · click to swap the segment");
        match action {
            Some((take, a, b)) if b > a => {
                midi.comp_range(take, a, b);
                true
            }
            _ => false,
        }
    }

    pub(super) fn keyboard(&self, ui: &mut Ui, rect: Rect, grid: Rect, scale: Option<crate::model::Scale>) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::PANEL);
        let lo = self.y_pitch(grid, grid.bottom()).clamp(0, 127) as u8;
        let hi = self.y_pitch(grid, grid.top()).clamp(0, 127) as u8;
        for pitch in lo..=hi {
            let y = self.pitch_y(grid, pitch);
            let r = Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), self.note_h));
            if is_black(pitch) {
                painter.rect_filled(Rect::from_min_size(r.min, vec2(rect.width() * 0.62, r.height())), 0.0, Color32::from_gray(26));
            } else {
                painter.rect_filled(r.shrink2(vec2(0.0, 0.5)), 0.0, Color32::from_gray(200));
            }
            if let Some(s) = scale
                && s.contains(pitch)
            {
                let mark = Rect::from_min_max(pos2(rect.right() - 5.0, r.top() + 1.0), pos2(rect.right() - 1.0, r.bottom() - 1.0));
                painter.rect_filled(mark, 0.0, if s.is_root(pitch) { theme::ACCENT } else { theme::ACCENT.gamma_multiply(0.7) });
                if s.is_root(pitch) && pitch % 12 != 0 && self.note_h >= 8.0 {
                    painter.text(pos2(r.right() - 6.0, r.center().y), Align2::RIGHT_CENTER, note_name(pitch), FontId::proportional(9.5), theme::ACCENT);
                }
            }
            if pitch % 12 == 0 {
                painter.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, Color32::from_gray(90)));
                painter.text(
                    pos2(r.right() - 4.0, r.center().y),
                    Align2::RIGHT_CENTER,
                    note_name(pitch),
                    FontId::proportional(9.5),
                    Color32::from_gray(60),
                );
            }
        }
        painter.line_segment([rect.right_top(), rect.right_bottom()], Stroke::new(1.0, theme::SEPARATOR));
    }

    pub(super) fn velocity_lane(&mut self, ui: &mut Ui, rect: Rect, notes: &mut [Note], color_of: &dyn Fn(usize) -> Color32) {
        let response = ui.interact(rect, ui.id().with("velocity"), Sense::click_and_drag());
        if (response.dragged_by(egui::PointerButton::Primary) || response.clicked())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let value = ((rect.bottom() - 3.0 - pos.y) / (rect.height() - 6.0)).clamp(0.0, 1.0);
            let restrict = !self.selected.is_empty();
            for (i, n) in notes.iter_mut().enumerate() {
                if restrict && !self.selected.contains(&i) {
                    continue;
                }
                if (self.axis.x(n.start) - pos.x).abs() <= 4.0 {
                    n.velocity = value;
                }
            }
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::PANEL_DARK);
        painter.line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0, theme::SEPARATOR));
        for (i, n) in notes.iter().enumerate() {
            let x = self.axis.x(n.start);
            if x < rect.left() - 4.0 || x > rect.right() + 4.0 {
                continue;
            }
            let top = rect.bottom() - 3.0 - n.velocity * (rect.height() - 6.0);
            let c = if self.selected.contains(&i) { theme::SELECT } else { color_of(i) };
            painter.line_segment([pos2(x + 1.5, rect.bottom()), pos2(x + 1.5, top)], Stroke::new(3.0, c.gamma_multiply(0.7)));
            painter.circle_filled(pos2(x + 1.5, top), 3.0, c);
        }
    }

    fn keys(&mut self, ui: &mut Ui, notes: &mut Vec<Note>, snap: crate::session::Snap) {
        let pressed = |action| ui.input_mut(|i| keymap::pressed(i, action));
        let (delete, all, dup, escape) = (pressed(Action::NoteDelete), pressed(Action::NoteSelectAll), pressed(Action::NoteDuplicate), pressed(Action::NoteDeselect));
        let (up, down, octave_up, octave_down, left, right) = (
            pressed(Action::NoteUp),
            pressed(Action::NoteDown),
            pressed(Action::OctaveUp),
            pressed(Action::OctaveDown),
            pressed(Action::NoteEarlier),
            pressed(Action::NoteLater),
        );
        if delete && !self.selected.is_empty() {
            let mut i = 0;
            notes.retain(|_| {
                let keep = !self.selected.contains(&i);
                i += 1;
                keep
            });
            self.selected.clear();
        }
        if all {
            self.selected = (0..notes.len()).collect();
        }
        if escape {
            self.selected.clear();
        }
        if dup && !self.selected.is_empty() {
            let picked: Vec<Note> = self.selected.iter().map(|i| notes[*i].clone()).collect();
            let lo = picked.iter().map(|n| n.start).fold(f64::MAX, f64::min);
            let hi = picked.iter().map(|n| n.end()).fold(f64::MIN, f64::max);
            let base = notes.len();
            for mut n in picked {
                n.start += hi - lo;
                n.id = fresh_note_id(notes);
                notes.push(n);
            }
            self.selected = (base..notes.len()).collect();
        }
        let dp = [(up, 1), (down, -1), (octave_up, 12), (octave_down, -12)].iter().filter(|(on, _)| *on).map(|(_, d)| *d).sum::<i32>();
        if dp != 0 && self.selected.iter().all(|i| (0..=127).contains(&(notes[*i].pitch as i32 + dp))) {
            for i in &self.selected {
                notes[*i].pitch = (notes[*i].pitch as i32 + dp) as u8;
            }
        }
        let step = snap.min_length();
        let dt = match (left, right) {
            (true, false) => -step,
            (false, true) => step,
            _ => 0.0,
        };
        if dt != 0.0 && self.selected.iter().all(|i| notes[*i].start + dt >= 0.0) {
            for i in &self.selected {
                notes[*i].start += dt;
            }
        }
    }
}
