use std::collections::BTreeSet;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    pos2, vec2,
};

use super::axis::TimeAxis;
use super::theme;
use crate::model::note_ops::LayerKind;
use crate::model::{ExpressionKind, MidiData, Note, fresh_note_id, split_note};
use crate::session::Tool;
use crate::session::{Focus, Session};
use crate::keymap::{self, Action};

const KEY_W: f32 = 56.0;
pub(super) const TAKE_H: f32 = 18.0;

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
    /// Dragging a slide handle: the knee moves where the glide starts, the end sets where it lands.
    Slide {
        index: usize,
        knee: bool,
    },
}

const HANDLE_R: f32 = 3.5;

pub struct PianoRoll {
    pub(super) axis: TimeAxis,
    pub(super) scroll_y: f32,
    pub(super) note_h: f32,
    pub(super) panning: bool,
    pub(super) selected: BTreeSet<usize>,
    drag: Drag,
    last_length: f64,
    swipe: Option<(u32, f64)>,
    slice_hint: Option<(f64, Option<usize>)>,
    /// A note layer the user asked for (Q, A, L): its kind, span, grid and the notes it was made from.
    pub(super) layer_request: Option<(LayerKind, f64, f64, f64, BTreeSet<u32>)>,
    /// Whether slides are drawn and editable (mirrors `Session::show_slides`).
    pub(super) slides: bool,
    /// The selected time range over the edited tracks, in the editor's beats. New layers span it.
    pub(super) time: Option<(f64, f64)>,
    hover: Option<Pos2>,
    /// The note whose curve the expression lane edits: the one under the pointer when it went down.
    curve_note: Option<u32>,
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
            last_length: 1.0,
            swipe: None,
            slice_hint: None,
            layer_request: None,
            slides: true,
            time: None,
            hover: None,
            curve_note: None,
        }
    }
}

/// The values the expression lane shows, bottom to top. Pitch shows an octave either way; a slide
/// that goes further runs off the lane.
fn lane_range(kind: ExpressionKind) -> (f32, f32) {
    match kind {
        ExpressionKind::Pitch => (-12.0, 12.0),
        _ => kind.range(),
    }
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

fn light(color: Color32) -> Color32 {
    Color32::from_rgb((color.r() as u16 / 2 + 120) as u8, (color.g() as u16 / 2 + 120) as u8, (color.b() as u16 / 2 + 120) as u8)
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

    /// The y of the middle of a (possibly fractional) pitch's row.
    fn pitch_cy(&self, grid: Rect, pitch: f32) -> f32 {
        grid.top() - self.scroll_y + (127.0 - pitch) * self.note_h + self.note_h / 2.0 + 0.5
    }

    /// Where a point of a note's slide shows: `at` a fraction of the note, `semitones` from its pitch.
    fn slide_pos(&self, grid: Rect, note: &Note, at: f32, semitones: f32) -> Pos2 {
        pos2(self.axis.x(note.start + at as f64 * note.length), self.pitch_cy(grid, note.pitch as f32 + semitones))
    }

    /// The slide drawn through a note, from its start to its end, shaped as it plays.
    fn slide_line(&self, grid: Rect, note: &Note) -> Vec<Pos2> {
        let width = self.axis.width(note.length).abs();
        let n = ((width / 3.0) as usize).clamp(2, 96);
        (0..=n).map(|k| k as f32 / n as f32).map(|f| self.slide_pos(grid, note, f, note.expression(ExpressionKind::Pitch, f))).collect()
    }

    /// The knee and end handles of a note's slide, shown while the note is hovered or selected. A
    /// note without a slide shows only a faint end handle inside its right end, for pulling one out.
    fn slide_handles(&self, grid: Rect, note: &Note, active: bool) -> Option<(Option<Pos2>, Pos2)> {
        if !self.slides || !active {
            return None;
        }
        if note.slide.is_empty() {
            let r = self.note_rect(grid, note);
            let zone = (r.width() / 3.0).min(6.0);
            return (r.width() > 20.0).then(|| (None, pos2(r.right() - zone - HANDLE_R - 2.0, r.center().y)));
        }
        let pitch = ExpressionKind::Pitch;
        let (first, last) = (note.slide[0], note.slide[note.slide.len() - 1]);
        let knee = self.slide_pos(grid, note, first.beat as f32, pitch.value(first.value));
        let end = self.slide_pos(grid, note, last.beat as f32, pitch.value(last.value));
        Some(((note.slide.len() > 1).then_some(knee), end))
    }

    /// Whether the pointer is over a note or along its slide, which shows the slide's handles.
    fn slide_active(&self, grid: Rect, notes: &[Note], i: usize, pos: Option<Pos2>) -> bool {
        if self.selected.contains(&i) {
            return true;
        }
        let Some(pos) = pos else { return false };
        let note = &notes[i];
        if self.note_rect(grid, note).expand(2.0).contains(pos) {
            return self.hit(grid, notes, pos).is_none_or(|h| h.0 == i);
        }
        !note.slide.is_empty() && self.slide_line(grid, note).windows(2).any(|w| egui::emath::Rect::from_two_pos(w[0], w[1]).expand(HANDLE_R + 3.0).contains(pos) && distance_to_segment(pos, w[0], w[1]) <= HANDLE_R + 3.0)
    }

    fn slide_hit(&self, grid: Rect, notes: &[Note], pos: Pos2) -> Option<(usize, bool)> {
        notes.iter().enumerate().rev().find_map(|(i, n)| {
            let (knee, end) = self.slide_handles(grid, n, self.slide_active(grid, notes, i, Some(pos)))?;
            if end.distance(pos) <= HANDLE_R + 3.0 {
                return Some((i, false));
            }
            knee.filter(|k| k.distance(pos) <= HANDLE_R + 3.0).map(|_| (i, true))
        })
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

        self.hover = response.hover_pos();
        if tool == Tool::Pointer
            && response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && let Some((index, knee)) = self.slide_hit(grid, notes, origin)
        {
            self.selected = BTreeSet::from([index]);
            self.drag = Drag::Slide { index, knee };
        }
        if tool == Tool::Pointer
            && matches!(self.drag, Drag::None)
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
                    super::cursor::trim(ui.ctx(), true, super::cursor::Grip::Trim);
                }
                Drag::Slide { index, knee } => {
                    let note = &mut notes[*index];
                    if *knee {
                        let beat = snap.apply(self.axis.beat(pos.x), bypass);
                        let last = note.slide.last().map_or(1.0, |p| p.beat);
                        let at = ((beat - note.start) / note.length).clamp(0.0, (last - 0.02).max(0.0));
                        if let Some(first) = note.slide.first_mut() {
                            first.beat = at;
                        }
                    } else {
                        let pitch = 127.0 - (pos.y - grid.top() + self.scroll_y - self.note_h / 2.0) / self.note_h;
                        let semitones = pitch - note.pitch as f32;
                        let semitones = if bypass { (semitones * 100.0).round() / 100.0 } else { semitones.round() };
                        let semitones = semitones.clamp(-48.0, 48.0);
                        if note.slide.is_empty() {
                            note.set_slide(0.5, semitones);
                        } else if let Some(last) = note.slide.last_mut() {
                            last.value = ExpressionKind::Pitch.normalize(semitones);
                        }
                    }
                    session.action_label = Some("Slide Note".into());
                    ui.ctx().set_cursor_icon(if *knee { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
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
                _ if let Some((i, _)) = self.slide_hit(grid, notes, pos)
                    && !notes[i].slide.is_empty() =>
                {
                    notes[i].slide.clear();
                    session.action_label = Some("Remove Slide".into());
                }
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
                    if let Some((_, knee)) = self.slide_hit(grid, notes, pos) {
                        ui.ctx().set_cursor_icon(if knee { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
                    } else if let Some((_, Edge::Right)) = self.hit(grid, notes, pos) {
                        super::cursor::trim(ui.ctx(), true, super::cursor::Grip::Trim);
                    }
                }
                Tool::Time => ui.ctx().set_cursor_icon(CursorIcon::Text),
                Tool::Pen => ui.ctx().set_cursor_icon(CursorIcon::Alias),
                Tool::Erase => ui.ctx().set_cursor_icon(CursorIcon::NoDrop),
                Tool::Slice => ui.ctx().set_cursor_icon(CursorIcon::Cell),
            }
        }

        if session.focus == Focus::Editor
            && !ui.ctx().wants_keyboard_input()
            && let Some(label) = self.keys(ui, notes, snap)
        {
            session.action_label = Some(label.into());
        }

    }

    pub(super) fn paint_rows(&self, painter: &egui::Painter, grid: Rect, meters: &[crate::model::Section], origin: f64) {
        painter.rect_filled(grid, 0.0, theme::bg());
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
                    Some(s) if s.is_root(pitch) => theme::scale_root(),
                    Some(s) if s.contains(pitch) => theme::scale_row(),
                    Some(_) => theme::scale_out(),
                    None if is_black(pitch) => theme::row_alt(),
                    None => theme::row(),
                };
                painter.rect_filled(Rect::from_x_y_ranges(x0..=x1, y..=y + self.note_h), 0.0, fill);
            }
            if i > 0 && m.scale != meters[i - 1].scale && x0 > grid.left() {
                painter.line_segment([pos2(x0, grid.top()), pos2(x0, grid.bottom())], Stroke::new(1.0_f32, theme::accent().gamma_multiply(0.5)));
            }
        }
        for pitch in lo_pitch..=hi_pitch {
            let y = self.pitch_y(grid, pitch);
            let row = Rect::from_min_size(pos2(grid.left(), y), vec2(grid.width(), self.note_h));
            if pitch % 12 == 0 {
                painter.line_segment([row.left_bottom(), row.right_bottom()], Stroke::new(1.0_f32, theme::grid_bar()));
            } else if pitch % 12 == 5 {
                painter.line_segment([row.left_bottom(), row.right_bottom()], Stroke::new(1.0_f32, theme::grid_sub()));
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
            let selected = self.selected.contains(&i);
            let base = if selected { light(color) } else { color };
            let fill = base.gamma_multiply(0.45 + 0.55 * note.velocity);
            let fill = Color32::from_rgb(fill.r(), fill.g(), fill.b());
            painter.rect_filled(r, 0.0, fill);
            painter.rect_stroke(
                r,
                0.0,
                Stroke::new(1.0_f32, if selected { theme::select() } else { Color32::from_black_alpha(140) }),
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
        if !self.slides {
            return;
        }
        let hover = self.hover.filter(|p| grid.contains(*p));
        for (i, note) in notes.iter().enumerate() {
            let r = self.note_rect(grid, note);
            if r.left() > grid.right() || r.right() < grid.left() {
                continue;
            }
            let color = light(color_of(i));
            if !note.slide.is_empty() {
                let line = self.slide_line(grid, note);
                painter.add(egui::Shape::line(line.clone(), Stroke::new(3.0_f32, Color32::from_black_alpha(120))));
                painter.add(egui::Shape::line(line.clone(), Stroke::new(1.5_f32, color)));
                let target = line[line.len() - 1];
                let ghost = Rect::from_min_max(pos2(target.x - (r.width() * 0.25).min(18.0), target.y - self.note_h / 2.0 + 1.0), pos2(target.x, target.y + self.note_h / 2.0 - 1.0));
                painter.rect_stroke(ghost, 0.0, Stroke::new(1.0_f32, color.gamma_multiply(0.6)), StrokeKind::Inside);
            }
            if let Some((knee, end)) = self.slide_handles(grid, note, self.slide_active(grid, notes, i, hover)) {
                let faint = note.slide.is_empty();
                for p in knee.into_iter().chain(std::iter::once(end)) {
                    painter.circle(p, HANDLE_R, if faint { color.gamma_multiply(0.35) } else { color }, Stroke::new(1.0_f32, Color32::from_black_alpha(160)));
                }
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
            painter.rect_filled(area, 0.0, theme::select().gamma_multiply(0.06));
            painter.rect_stroke(area, 0.0, Stroke::new(1.0_f32, theme::select().gamma_multiply(0.5)), StrokeKind::Inside);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn takes_panel(&mut self, ui: &mut Ui, rect: Rect, midi: &mut MidiData, color: Color32, snap: crate::session::Snap, bypass: bool, range: (f64, f64), axis: &TimeAxis) -> bool {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::panel_dark());
        painter.line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0_f32, theme::separator()));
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
                let seg = Rect::from_min_max(pos2(axis.x(a).max(lane.left()), lane.top() + 1.0), pos2(axis.x(b).min(lane.right()), lane.bottom() - 1.0));
                if seg.width() > 0.0 {
                    painter.rect_filled(seg, 0.0, color.gamma_multiply(0.28));
                    painter.rect_stroke(seg, 0.0, Stroke::new(1.0_f32, color.gamma_multiply(0.8)), StrokeKind::Inside);
                }
            }
            let (lo, hi) = take.notes.iter().fold((127u8, 0u8), |(lo, hi), n| (lo.min(n.pitch), hi.max(n.pitch)));
            let span = (hi.saturating_sub(lo) as f32).max(1.0);
            for n in &take.notes {
                let x0 = axis.x(n.start);
                let x1 = axis.x(n.end()).max(x0 + 2.0);
                if x1 < lane.left() || x0 > lane.right() {
                    continue;
                }
                let y = lane.bottom() - 3.0 - (n.pitch - lo) as f32 / span * (lane.height() - 6.0);
                painter.line_segment([pos2(x0.max(lane.left()), y), pos2(x1.min(lane.right()), y)], Stroke::new(2.0_f32, theme::text_dim().gamma_multiply(0.7)));
                for &(a, b) in &segments {
                    let (from, to) = (n.start.max(a), n.end().min(b));
                    if to > from {
                        let (fx, tx) = (axis.x(from).max(lane.left()), axis.x(to).max(axis.x(from) + 2.0).min(lane.right()));
                        painter.line_segment([pos2(fx, y), pos2(tx, y)], Stroke::new(2.0_f32, color));
                    }
                }
            }
            let label = Rect::from_min_max(r.min, pos2(lanes.left(), r.bottom()));
            let used = !segments.is_empty();
            painter.rect_filled(label, 0.0, if used { color.gamma_multiply(0.22) } else { theme::panel() });
            painter.text(
                pos2(label.left() + 6.0, label.center().y),
                Align2::LEFT_CENTER,
                format!("Take {}", i + 1),
                FontId::proportional(10.0),
                if used { theme::text() } else { theme::text_dim() },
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
            self.swipe = Some((take, snap.apply(axis.beat(origin.x), bypass)));
        }
        if let Some((take, from)) = self.swipe
            && let Some(pos) = response.interact_pointer_pos().or(response.hover_pos())
        {
            let to = snap.apply(axis.beat(pos.x), bypass);
            let (a, b) = (from.min(to).max(range.0), from.max(to).min(range.1));
            if let Some(i) = midi.takes.iter().position(|t| t.id == take) {
                let r = row(i);
                let preview = Rect::from_min_max(pos2(axis.x(a), r.top()), pos2(axis.x(b), r.bottom()));
                painter.rect_filled(preview, 0.0, theme::select().gamma_multiply(0.15));
                painter.rect_stroke(preview, 0.0, Stroke::new(1.0_f32, theme::select()), StrokeKind::Inside);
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
            let beat = axis.beat(pos.x);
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
        painter.rect_filled(rect, 0.0, theme::panel());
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
                painter.rect_filled(mark, 0.0, if s.is_root(pitch) { theme::accent() } else { theme::accent().gamma_multiply(0.7) });
                if s.is_root(pitch) && pitch % 12 != 0 && self.note_h >= 8.0 {
                    painter.text(pos2(r.right() - 6.0, r.center().y), Align2::RIGHT_CENTER, note_name(pitch), FontId::proportional(9.5), theme::accent());
                }
            }
            if pitch % 12 == 0 {
                painter.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0_f32, Color32::from_gray(90)));
                painter.text(
                    pos2(r.right() - 4.0, r.center().y),
                    Align2::RIGHT_CENTER,
                    note_name(pitch),
                    FontId::proportional(9.5),
                    Color32::from_gray(60),
                );
            }
        }
        painter.line_segment([rect.right_top(), rect.right_bottom()], Stroke::new(1.0_f32, theme::separator()));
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
        painter.rect_filled(rect, 0.0, theme::panel_dark());
        painter.line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0_f32, theme::separator()));
        for (i, n) in notes.iter().enumerate() {
            let x = self.axis.x(n.start);
            if x < rect.left() - 4.0 || x > rect.right() + 4.0 {
                continue;
            }
            let top = rect.bottom() - 3.0 - n.velocity * (rect.height() - 6.0);
            let c = if self.selected.contains(&i) { theme::select() } else { color_of(i) };
            painter.line_segment([pos2(x + 1.5, rect.bottom()), pos2(x + 1.5, top)], Stroke::new(3.0_f32, c.gamma_multiply(0.7)));
            painter.circle_filled(pos2(x + 1.5, top), 3.0, c);
        }
    }

    /// The lane under the notes for one kind of expression: each note's curve across its length,
    /// its points edited as automation's are (click or drag to add and move one, alt-click deletes,
    /// alt-drag bends a segment, right-click shapes it). The note edited is the one under the pointer
    /// whose curve passes nearest it, of the selected ones when some are; right-clicking away from its
    /// points clears its curve. Returns what was done.
    pub(super) fn expression_lane(&mut self, ui: &mut Ui, rect: Rect, notes: &mut [Note], kind: ExpressionKind, snap: crate::session::Snap, color_of: &dyn Fn(usize) -> Color32) -> Option<String> {
        let (lo, hi) = lane_range(kind);
        let span = (kind.normalize(lo), kind.normalize(hi));
        // As the lane editor lays values out.
        let y_of = |v: f32| rect.bottom() - 4.0 - (kind.normalize(v) - span.0) / (span.1 - span.0) * (rect.height() - 8.0);
        let span_x = |n: &Note| (self.axis.x(n.start), self.axis.x(n.end()));
        let editable = |i: usize| self.selected.is_empty() || self.selected.contains(&i);
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|p| rect.contains(*p));
        if !ui.input(|i| i.pointer.any_down()) {
            // The note nearest the pointer: by its points, else by its curve under it.
            let nearest = pointer.and_then(|p| {
                notes
                    .iter()
                    .enumerate()
                    .filter(|(i, n)| editable(*i) && (span_x(n).0 - 4.0..=span_x(n).1 + 4.0).contains(&p.x))
                    .map(|(i, n)| {
                        let (x0, x1) = span_x(n);
                        let at = ((p.x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
                        let line = (y_of(n.expression(kind, at)) - p.y).abs();
                        let point = n.curve(kind).iter().map(|q| pos2(x0 + q.beat as f32 * (x1 - x0), y_of(kind.value(q.value))).distance(p)).fold(f32::MAX, f32::min);
                        (i, line.min(point))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i)
            });
            self.curve_note = nearest.map(|i| notes[i].id);
        }
        let active = self.curve_note.and_then(|id| notes.iter().position(|n| n.id == id));

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::panel_dark());
        painter.line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0_f32, theme::separator()));
        let rest_y = y_of(kind.rest());
        if kind.rest() > lo {
            painter.hline(rect.x_range(), rest_y, Stroke::new(1.0_f32, theme::separator()));
        }
        for (i, n) in notes.iter().enumerate() {
            let (x0, x1) = span_x(n);
            if x1 < rect.left() || x0 > rect.right() {
                continue;
            }
            let c = if self.selected.contains(&i) { theme::select() } else { color_of(i) };
            painter.vline(x0, rect.shrink2(vec2(0.0, 4.0)).y_range(), Stroke::new(1.0_f32, c.gamma_multiply(0.5)));
            if Some(i) == active {
                continue;
            }
            if n.curve(kind).is_empty() {
                painter.line_segment([pos2(x0, rest_y), pos2(x1, rest_y)], Stroke::new(1.5_f32, c.gamma_multiply(0.35)));
                continue;
            }
            let steps = (((x1 - x0) / 3.0) as usize).clamp(2, 96);
            let line: Vec<Pos2> = (0..=steps).map(|k| k as f32 / steps as f32).map(|f| pos2(x0 + f * (x1 - x0), y_of(n.expression(kind, f)))).collect();
            let mut fill = egui::Mesh::default();
            let shade = c.gamma_multiply(0.22);
            for w in line.windows(2) {
                let k = fill.vertices.len() as u32;
                for p in [w[0], w[1], pos2(w[1].x, rest_y), pos2(w[0].x, rest_y)] {
                    fill.colored_vertex(p, shade);
                }
                fill.add_triangle(k, k + 1, k + 2);
                fill.add_triangle(k, k + 2, k + 3);
            }
            painter.add(fill);
            painter.line(line, Stroke::new(1.5_f32, c));
            for q in n.curve(kind) {
                painter.circle_filled(pos2(x0 + q.beat as f32 * (x1 - x0), y_of(kind.value(q.value))), 2.0, c.gamma_multiply(0.8));
            }
        }

        let i = active?;
        let note = &mut notes[i];
        let (x0, x1) = span_x(note);
        let area = Rect::from_x_y_ranges(x0..=x1.max(x0 + 1.0), rect.y_range());
        let axis = TimeAxis { left: x0, scroll: 0.0, px_per_beat: (x1 - x0).max(1.0) };
        // The song's grid, in fractions of the note.
        let snap = match snap {
            crate::session::Snap::Grid(g) => crate::session::Snap::Grid(g / note.length.max(1e-9)),
            off => off,
        };
        let step = (kind == ExpressionKind::Pitch).then(|| kind.normalize(1.0) - kind.normalize(0.0));
        let lane = super::automation::Lane { span, bars: None, step, beats: (0.0, 1.0) };
        let color = if self.selected.contains(&i) { theme::select() } else { color_of(i) };
        let id = ui.id().with("expression_curve");
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        let response = super::automation::edit_points(&mut child, area, id, note.curve_mut(kind), &kind.param(), &axis, snap, color, &lane, true);
        let on_point = |n: &Note, p: Pos2| n.curve(kind).iter().any(|q| pos2(axis.x(q.beat), y_of(kind.value(q.value))).distance(p) <= 6.0);
        let clear_key = id.with("clear");
        if response.secondary_clicked() {
            let away = response.interact_pointer_pos().is_some_and(|p| !on_point(note, p));
            ui.data_mut(|d| d.insert_temp(clear_key, away && !note.curve(kind).is_empty()));
        }
        let mut cleared = false;
        if ui.data(|d| d.get_temp::<bool>(clear_key)).unwrap_or(false) {
            egui::Popup::context_menu(&response).id(clear_key).show(|ui| {
                if super::widgets::menu_item(ui, format!("Clear {}", kind.label())).on_hover_text("Take this note's curve away: it stays at rest").clicked() {
                    note.curve_mut(kind).clear();
                    cleared = true;
                    ui.close();
                }
            });
        }
        if cleared {
            Some(format!("Clear {}", kind.label()))
        } else {
            response.changed().then(|| format!("Edit {}", kind.label()))
        }
    }

    fn keys(&mut self, ui: &mut Ui, notes: &mut Vec<Note>, snap: crate::session::Snap) -> Option<&'static str> {
        let pressed = |action| ui.input_mut(|i| keymap::pressed(i, action));
        let selected: BTreeSet<u32> = self.selected.iter().filter_map(|i| notes.get(*i)).map(|n| n.id).collect();
        let grid = match snap {
            crate::session::Snap::Grid(g) => g,
            crate::session::Snap::Off => 0.25,
        };
        // Q, A and L don't edit the notes: they ask for a layer over the selected notes (or all of them)
        // that the track applies when it plays.
        let kind = if pressed(Action::NoteQuantize) {
            Some(LayerKind::Quantize)
        } else if pressed(Action::NoteArpeggiate) {
            Some(LayerKind::Arpeggiate)
        } else if pressed(Action::NoteLegato) {
            Some(LayerKind::Legato)
        } else {
            None
        };
        if pressed(Action::NoteSlide) {
            crate::model::note_ops::slide_to_next(notes, &selected);
            return Some("Slide Notes");
        }
        if let Some(kind) = kind {
            let inside = |n: &Note| self.time.is_none_or(|(a, b)| n.start >= a - 1e-9 && n.start < b - 1e-9);
            let chosen: Vec<&Note> = notes.iter().filter(|n| (selected.is_empty() || selected.contains(&n.id)) && inside(n)).collect();
            let ids = chosen.iter().map(|n| n.id).collect();
            match self.time {
                // A selected time range is the layer's span, whatever notes are in it.
                Some((a, b)) if b > a => self.layer_request = Some((kind, a.max(0.0), b, grid, ids)),
                _ => {
                    let start = chosen.iter().map(|n| n.start).fold(f64::MAX, f64::min);
                    let end = chosen.iter().map(|n| n.end()).fold(f64::MIN, f64::max);
                    if start < end {
                        self.layer_request = Some((kind, (start / grid).floor() * grid, ((end / grid).ceil() * grid).max(start + grid), grid, ids));
                    }
                }
            }
            return None;
        }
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
        None
    }
}
