use std::collections::BTreeSet;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    pos2, vec2,
};

use super::axis::TimeAxis;
use super::theme;
use crate::model::note_ops::{self, LayerKind, LayerResult};
use crate::model::{ExpressionKind, MidiData, Note, cut_note, fresh_note_id};
use crate::session::{NoteBoard, NoteLane, Snap, Tool};
use crate::session::Session;
use crate::keymap::{self, Action};

#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Body,
    Right,
}

/// A note being dragged, as it was when the drag began.
struct Held {
    id: u32,
    pitch: u8,
    start: f64,
    length: f64,
}

impl Held {
    fn of(note: &Note) -> Self {
        Self { id: note.id, pitch: note.pitch, start: note.start, length: note.length }
    }
}

enum Drag {
    None,
    Move {
        anchor_beat: f64,
        anchor_pitch: i32,
        /// The note under the pointer, by its place in `items`, as below.
        primary: usize,
        items: Vec<Held>,
    },
    /// By a note's end: every note as much longer, or with its modifier held all of them stretched.
    Resize {
        primary: usize,
        items: Vec<Held>,
    },
    Marquee {
        origin: Pos2,
        base: BTreeSet<usize>,
    },
    Erase,
    /// The slice tool drawn across notes from `origin`: each it crosses is cut where it is crossed.
    Cut {
        origin: Pos2,
    },
    /// The brush, from where it was last.
    Brush {
        last: Pos2,
    },
    /// Strums the chords of the notes that were, by the one at `grabbed`, from the beat it was held at.
    Strum {
        anchor_beat: f64,
        grabbed: usize,
        was: Vec<Note>,
    },
}

/// The bars held in the lane under the notes, dragged together from what they were.
struct Together {
    from_y: f32,
    was: Vec<Note>,
}

const HANDLE_R: f32 = 3.5;
/// How long a note clicked is heard at least, in seconds.
const HEARD: f64 = 0.15;

pub struct PianoRoll {
    pub(super) axis: TimeAxis,
    pub(super) scroll_y: f32,
    pub(super) note_h: f32,
    pub(super) panning: bool,
    pub(super) selected: BTreeSet<usize>,
    drag: Drag,
    together: Option<Together>,
    last_length: f64,
    takes: super::takes_lane::TakesLane,
    slice_hint: Option<f64>,
    /// Where the slice tool would cut notes: x, top and bottom of each.
    cut_marks: Vec<(f32, f32, f32)>,
    /// What the user asked to have done to notes (Q, A, L), at once or by a layer.
    pub(super) asked: Option<super::note_layers::Asked>,
    /// Where notes are pasted.
    pub(super) paste_at: f64,
    /// The selected time range over the edited tracks, in the editor's beats. New layers span it.
    pub(super) time: Option<(f64, f64)>,
    hover: Option<Pos2>,
    /// The note a click with the pen would draw where the pointer is, shown faintly there.
    ghost: Option<Note>,
    /// The note whose expression curve is being edited: the one nearest the pointer when it went down.
    curve_note: Option<u32>,
    /// Folded, the only pitches shown, top to bottom; otherwise all 128.
    pub(super) rows: Option<Vec<u8>>,
    /// What the instrument plays on a pitch, shown on its key and its notes while folded.
    pub(super) labels: std::collections::HashMap<u8, String>,
    /// Asked for from the keyboard: fold or unfold.
    pub(super) fold_toggle: bool,
    /// Where the notes were last shown.
    pub(super) grid: Rect,
    /// The note the mouse holds, drawing or moving it: its pitch and how hard.
    held: Option<(u8, f32)>,
    /// What of the mouse's is heard, and until when at least.
    heard: Option<(u8, f32, f64)>,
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
            together: None,
            last_length: 1.0,
            takes: Default::default(),
            slice_hint: None,
            cut_marks: Vec::new(),
            asked: None,
            paste_at: 0.0,
            time: None,
            hover: None,
            ghost: None,
            curve_note: None,
            rows: None,
            labels: std::collections::HashMap::new(),
            fold_toggle: false,
            grid: Rect::NOTHING,
            held: None,
            heard: None,
        }
    }
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

/// The notes of `items` that are still among `notes`, each with what it was. One can leave them under
/// the pointer: moved out of the stretch its take plays in a comp.
fn still_there<'a>(notes: &'a mut [Note], items: &'a [Held]) -> impl Iterator<Item = (&'a mut Note, &'a Held)> {
    notes.iter_mut().filter_map(|n| items.iter().find(|i| i.id == n.id).map(|was| (n, was)))
}

/// How long a step of the grid is, in beats: a sixteenth with the grid off.
fn steps(snap: Snap) -> f64 {
    match snap {
        Snap::Grid(g) => g,
        Snap::Off => 0.25,
    }
}

fn light(color: Color32) -> Color32 {
    Color32::from_rgb((color.r() as u16 / 2 + 120) as u8, (color.g() as u16 / 2 + 120) as u8, (color.b() as u16 / 2 + 120) as u8)
}

pub(super) fn is_black(pitch: u8) -> bool {
    matches!(pitch % 12, 1 | 3 | 6 | 8 | 10)
}

pub fn note_name(pitch: u8) -> String {
    format!("{}{}", crate::model::NOTE_NAMES[pitch as usize % 12], pitch as i32 / 12 - 2)
}

impl PianoRoll {
    /// How many rows there are: 128, or the pitches folded to.
    pub(super) fn row_count(&self) -> usize {
        self.rows.as_ref().map_or(128, |r| r.len().max(1))
    }

    /// The row a (possibly fractional) pitch is on, from the top. Folded, a pitch between two shown
    /// ones falls between their rows, so a slide still passes through the rows it crosses.
    pub(super) fn row_of(&self, pitch: f32) -> f32 {
        let Some(rows) = self.rows.as_ref().filter(|r| !r.is_empty()) else { return 127.0 - pitch };
        let (top, bottom) = (rows[0] as f32, rows[rows.len() - 1] as f32);
        if pitch >= top {
            return top - pitch;
        }
        if pitch <= bottom {
            return (rows.len() - 1) as f32 + bottom - pitch;
        }
        let i = rows.iter().position(|p| (*p as f32) <= pitch).unwrap_or(rows.len() - 1).max(1);
        let (above, below) = (rows[i - 1] as f32, rows[i] as f32);
        (i - 1) as f32 + (above - pitch) / (above - below)
    }

    /// The pitch on row `row`, the nearest end's beyond them.
    pub(super) fn pitch_of_row(&self, row: i32) -> i32 {
        match self.rows.as_ref().filter(|r| !r.is_empty()) {
            Some(rows) => rows[row.clamp(0, rows.len() as i32 - 1) as usize] as i32,
            None => 127 - row,
        }
    }

    fn y_row(&self, grid: Rect, y: f32) -> i32 {
        ((y - grid.top() + self.scroll_y) / self.note_h).floor() as i32
    }

    fn row_y(&self, grid: Rect, row: f32) -> f32 {
        grid.top() - self.scroll_y + row * self.note_h
    }

    fn pitch_y(&self, grid: Rect, pitch: u8) -> f32 {
        self.row_y(grid, self.row_of(pitch as f32))
    }

    pub(super) fn y_pitch(&self, grid: Rect, y: f32) -> i32 {
        self.pitch_of_row(self.y_row(grid, y))
    }

    /// The pitch at `y`, each row reaching half a semitone either way of its own.
    pub(super) fn pitch_at(&self, grid: Rect, y: f32) -> f32 {
        let row = (y - grid.top() + self.scroll_y) / self.note_h;
        self.pitch_of_row(row.floor() as i32) as f32 + 0.5 - (row - row.floor())
    }

    /// Where `pitch_at` gives `pitch`.
    pub(super) fn y_at(&self, grid: Rect, pitch: f32) -> f32 {
        let key = pitch.round();
        self.row_y(grid, self.row_of(key) + 0.5 - (pitch - key))
    }

    /// Scrolls to `pitch` unless it is in sight in `grid`.
    pub(super) fn reveal(&mut self, grid: Rect, pitch: f32) {
        let y = self.y_at(grid, pitch);
        if !grid.shrink2(egui::vec2(0.0, self.note_h)).y_range().contains(y) {
            self.scroll_y += y - grid.center().y;
        }
    }

    /// The y of the middle of a (possibly fractional) pitch's row.
    fn pitch_cy(&self, grid: Rect, pitch: f32) -> f32 {
        self.row_y(grid, self.row_of(pitch)) + self.note_h / 2.0 + 0.5
    }

    /// The rows in sight, top to bottom, with their pitches.
    fn rows_in(&self, grid: Rect) -> impl Iterator<Item = (i32, u8)> + '_ {
        let last = self.row_count() as i32 - 1;
        let (first, end) = (self.y_row(grid, grid.top()).clamp(0, last), self.y_row(grid, grid.bottom()).clamp(0, last));
        (first..=end).map(move |row| (row, self.pitch_of_row(row).clamp(0, 127) as u8))
    }

    /// What a pitch is called: the instrument's name for it while folded, else its note name.
    fn label(&self, pitch: u8) -> String {
        self.labels.get(&pitch).cloned().unwrap_or_else(|| note_name(pitch))
    }

    pub(super) fn note_rect(&self, grid: Rect, note: &Note) -> Rect {
        let y = self.pitch_y(grid, note.pitch);
        Rect::from_min_max(
            pos2(self.axis.x_written(note.start), y + 1.0),
            pos2(self.axis.x_written(note.end()).max(self.axis.x_written(note.start) + 3.0), y + self.note_h),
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

    /// The notes a cut from `from` to `to` crosses, with where: the line's x at each one's row,
    /// snapped. A click (the two the same) cuts the notes under it.
    fn cuts(&self, grid: Rect, notes: &[Note], from: Pos2, to: Pos2, snap: Snap, bypass: bool) -> Vec<(usize, f64)> {
        let (top, bottom) = (from.y.min(to.y), from.y.max(to.y));
        notes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                let r = self.note_rect(grid, n);
                if r.bottom() < top || r.top() > bottom {
                    return None;
                }
                let t = if bottom - top < 0.5 { 0.0 } else { (r.center().y.clamp(top, bottom) - from.y) / (to.y - from.y) };
                let x = from.x + (to.x - from.x) * t;
                if x < r.left() || x > r.right() {
                    return None;
                }
                let beat = snap.apply(self.axis.written(x), bypass);
                (beat > n.start + 1e-9 && beat < n.end() - 1e-9).then_some((i, beat))
            })
            .collect()
    }

    /// The note a click at `pos` draws: on its row, from the step it is in, as long as the last
    /// one drawn or picked.
    fn drawn_note(&self, grid: Rect, pos: Pos2, snap: Snap, bypass: bool) -> Note {
        let pitch = self.y_pitch(grid, pos.y).clamp(0, 127) as u8;
        let start = snap.floor(self.axis.written(pos.x), bypass).max(0.0);
        Note::new(pitch, start, self.last_length, 0.8)
    }

    /// The note the brush draws at `pos`: the step of the grid there, all of it. With the grid off, a
    /// sixteenth.
    fn brushed(&self, grid: Rect, pos: Pos2, snap: Snap) -> Note {
        let step = steps(snap);
        let pitch = self.y_pitch(grid, pos.y).clamp(0, 127) as u8;
        Note::new(pitch, (self.axis.written(pos.x) / step + 1e-9).floor().max(0.0) * step, step, 0.8)
    }

    /// Draws a note in every step of the grid the brush crosses on its way, where none is on that pitch.
    fn brush(&mut self, grid: Rect, notes: &mut Vec<Note>, from: Pos2, to: Pos2, snap: Snap) -> bool {
        let count = notes.len();
        // A look at least every step, and every row where it goes up or down steeply.
        let step = (self.axis.px_per_beat * steps(snap) as f32).min(self.note_h).max(2.0) / 2.0;
        let looks = ((to - from).length() / step).ceil().max(1.0) as usize;
        for k in 0..=looks {
            let note = self.brushed(grid, from + (to - from) * (k as f32 / looks as f32), snap);
            if !notes.iter().any(|n| n.pitch == note.pitch && n.start < note.end() - 1e-6 && n.end() > note.start + 1e-6) {
                notes.push(Note { id: fresh_note_id(notes), ..note });
            }
        }
        if notes.len() > count {
            self.selected.clear();
        }
        notes.len() > count
    }

    /// The note the pen would draw where the pointer is, while it is over no note.
    pub(super) fn ghost(&self) -> Option<&Note> {
        self.ghost.as_ref()
    }

    /// The note the pen would draw, faintly: outlined in the colour it would have.
    pub(super) fn paint_ghost(&self, painter: &egui::Painter, grid: Rect, note: &Note, color: Color32) {
        let r = self.note_rect(grid, note);
        if r.intersects(grid) {
            let body = Rect::from_min_max(r.min, pos2((r.right() - 1.0).max(r.left() + 2.0), r.bottom()));
            painter.rect_filled(body, 0.0, color.gamma_multiply(0.25));
            painter.rect_stroke(body, 0.0, Stroke::new(1.0_f32, color.gamma_multiply(0.8)), StrokeKind::Inside);
        }
    }

    /// Has a drag follow its notes when writing them into their clips gave them other ids.
    pub(super) fn rename(&mut self, renamed: impl Fn(u32) -> u32) {
        if let Drag::Move { items, .. } | Drag::Resize { items, .. } = &mut self.drag {
            items.iter_mut().for_each(|i| i.id = renamed(i.id));
        }
        let strummed = if let Drag::Strum { was, .. } = &mut self.drag { Some(was) } else { None };
        for was in strummed.into_iter().chain(self.together.as_mut().map(|t| &mut t.was)) {
            was.iter_mut().for_each(|n| n.id = renamed(n.id));
        }
    }

    fn cut(&mut self, grid: Rect, notes: &mut Vec<Note>, from: Pos2, to: Pos2, snap: Snap, bypass: bool) -> bool {
        let cuts = self.cuts(grid, notes, from, to, snap, bypass);
        for (i, beat) in &cuts {
            cut_note(notes, *i, *beat);
        }
        if !cuts.is_empty() {
            self.selected.clear();
        }
        !cuts.is_empty()
    }

    pub(super) fn interact(&mut self, ui: &mut Ui, response: &egui::Response, grid: Rect, notes: &mut Vec<Note>, session: &mut Session, bypass: bool) {
        let snap = session.grid.snap(self.axis.px_per_beat);
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        self.grid = grid;
        self.slice_hint = None;
        self.cut_marks.clear();
        // The slice tool cuts the notes it's clicked or drawn across; with its shortcut, the clip
        // (see the clip editor), across all of it.
        let slicing_clip = session.tool == Tool::Slice && keymap::active(ui, Action::SliceClip);
        if session.tool == Tool::Slice
            && let Some(pos) = pointer.filter(|_| response.hovered() || response.dragged())
        {
            if slicing_clip {
                self.slice_hint = Some(snap.apply(self.axis.written(pos.x), bypass));
            } else {
                let from = if let Drag::Cut { origin } = self.drag { origin } else { pos };
                self.cut_marks = self
                    .cuts(grid, notes, from, pos, snap, bypass)
                    .into_iter()
                    .map(|(i, beat)| {
                        let r = self.note_rect(grid, &notes[i]);
                        (self.axis.x_written(beat), r.top(), r.bottom())
                    })
                    .collect();
            }
        }
        let tool = session.tool;
        if tool == Tool::Brush {
            let from = match self.drag {
                Drag::Brush { last } => Some(last),
                _ if response.drag_started_by(egui::PointerButton::Primary) => ui.input(|i| i.pointer.press_origin()),
                _ if response.clicked() => pointer,
                _ => None,
            };
            if let (Some(from), Some(to)) = (from, pointer) {
                if response.dragged_by(egui::PointerButton::Primary) {
                    self.drag = Drag::Brush { last: to };
                }
                if self.brush(grid, notes, from, to, snap) {
                    session.action_label = Some("Draw Notes".into());
                }
            }
        }
        if tool != Tool::Pointer {
            if response.drag_started_by(egui::PointerButton::Primary)
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                let beat = self.axis.written(origin.x);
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
                        self.drag = Drag::Resize { primary: 0, items: vec![Held::of(&notes[index])] };
                    }
                    Tool::Slice if !slicing_clip => self.drag = Drag::Cut { origin },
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
                let hit = self.hit(grid, notes, pos);
                match (tool, hit) {
                    (Tool::Pen, None) => {
                        let mut note = self.drawn_note(grid, pos, snap, bypass);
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
                    (Tool::Slice, Some(_)) if !slicing_clip && self.cut(grid, notes, pos, pos, snap, bypass) => {
                        session.action_label = Some("Cut Note".into());
                    }
                    _ => {}
                }
            }
            // The pen's and the brush's right button erases, as the eraser does: a click the note under it, a
            // drag each note it crosses.
            if tool.draws() {
                let erase = if response.drag_started_by(egui::PointerButton::Secondary) {
                    self.drag = Drag::Erase;
                    ui.input(|i| i.pointer.press_origin())
                } else if response.secondary_clicked() {
                    pointer
                } else {
                    None
                };
                if let Some((i, _)) = erase.and_then(|pos| self.hit(grid, notes, pos)) {
                    notes.remove(i);
                    self.selected.clear();
                    session.action_label = Some("Erase Note".into());
                }
            }
        }

        self.hover = response.hover_pos();
        if tool == Tool::Pointer
            && matches!(self.drag, Drag::None)
            && response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let gesture = keymap::gesture_held(ui, &[Action::AddToSelection, Action::CopyDrag, Action::NoteStrum]);
            let copy = gesture == Some(Action::CopyDrag);
            let shift = keymap::active(ui, Action::AddToSelection);
            self.drag = match self.hit(grid, notes, origin) {
                Some((index, _)) if gesture == Some(Action::NoteStrum) => {
                    // The chord it is in, or those of all the notes picked with it.
                    if self.selected.len() < 2 || !self.selected.contains(&index) {
                        self.selected = note_ops::chord_of(notes, index);
                    }
                    let grabbed = self.selected.iter().position(|i| *i == index).unwrap_or(0);
                    Drag::Strum { anchor_beat: self.axis.written(origin.x), grabbed, was: self.selected.iter().map(|i| notes[*i].clone()).collect() }
                }
                Some((index, edge)) => {
                    if !self.selected.contains(&index) {
                        if !shift {
                            self.selected.clear();
                        }
                        self.selected.insert(index);
                    }
                    let primary = self.selected.iter().position(|i| *i == index).unwrap_or(0);
                    let held = |notes: &[Note], selected: &BTreeSet<usize>| selected.iter().map(|i| Held::of(&notes[*i])).collect();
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
                                anchor_beat: self.axis.written(origin.x),
                                anchor_pitch: self.y_pitch(grid, origin.y),
                                primary,
                                items: held(notes, &self.selected),
                            }
                        }
                        Edge::Right => Drag::Resize { primary, items: held(notes, &self.selected) },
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
                    let primary_start = items[*primary].start;
                    let min_start = items.iter().map(|i| i.start).fold(f64::MAX, f64::min);
                    let target = snap.apply(primary_start + self.axis.written(pos.x) - anchor_beat, bypass);
                    let delta = (target - primary_start).max(-min_start);
                    // By rows, so folded the notes only land on the pitches shown.
                    let row = |pitch: u8| self.row_of(pitch as f32).round() as i32;
                    let top = items.iter().map(|i| row(i.pitch)).min().unwrap_or(0);
                    let bottom = items.iter().map(|i| row(i.pitch)).max().unwrap_or(0);
                    let last = self.row_count() as i32 - 1;
                    let rows = (self.y_row(grid, pos.y) - row((*anchor_pitch).clamp(0, 127) as u8)).clamp(-top, last - bottom);
                    for (n, was) in still_there(notes, items) {
                        n.start = was.start + delta;
                        n.pitch = self.pitch_of_row(row(was.pitch) + rows).clamp(0, 127) as u8;
                    }
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                }
                Drag::Resize { primary, items } => {
                    let grabbed = &items[*primary];
                    let end = snap.apply(self.axis.written(pos.x), bypass);
                    // Looked at all through the drag, so it can be pressed or let go on the way.
                    let stretch = keymap::active(ui, Action::NoteStretch) && items.len() > 1;
                    let (did, grip);
                    if stretch {
                        let from = items.iter().map(|i| i.start).fold(f64::MAX, f64::min);
                        let shortest = items.iter().map(|i| i.length).fold(f64::MAX, f64::min);
                        let factor = note_ops::stretch_factor((end - from) / (grabbed.start + grabbed.length - from), shortest);
                        for (n, was) in still_there(notes, items) {
                            n.start = from + (was.start - from) * factor;
                            n.length = was.length * factor;
                        }
                        self.last_length = grabbed.length * factor;
                        (did, grip) = ("Stretch", super::cursor::Grip::Stretch);
                    } else {
                        let min = snap.min_length();
                        let new_len = (end - grabbed.start).max(min);
                        let delta = new_len - grabbed.length;
                        for (n, was) in still_there(notes, items) {
                            n.start = was.start;
                            n.length = (was.length + delta).max(min);
                        }
                        self.last_length = new_len;
                        (did, grip) = ("Resize", super::cursor::Grip::Trim);
                    }
                    // Named for what it does: lengthening into another take's stretch changes the
                    // comp too, which would name the step otherwise.
                    if tool == Tool::Pointer {
                        session.action_label = Some(if items.len() == 1 { format!("{did} Note") } else { format!("{did} {} Notes", items.len()) });
                    }
                    super::cursor::trim(ui.ctx(), true, grip);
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
                // As far as it is dragged, off the grid: a strum is finer than its steps.
                Drag::Strum { anchor_beat, grabbed, was } => {
                    let mut strummed = was.clone();
                    note_ops::strum_by(&mut strummed, *grabbed, self.axis.written(pos.x) - anchor_beat);
                    for n in notes.iter_mut() {
                        if let Some(s) = strummed.iter().find(|s| s.id == n.id) {
                            (n.start, n.length) = (s.start, s.length);
                        }
                    }
                    session.action_label = Some("Strum Notes".into());
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
                Drag::Cut { .. } | Drag::Brush { .. } | Drag::None => {}
            }
        }
        if response.drag_stopped() {
            if let Drag::Cut { origin } = self.drag
                && let Some(pos) = pointer
                && self.cut(grid, notes, origin, pos, snap, bypass)
            {
                session.action_label = Some("Cut Notes".into());
            }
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
                    let mut note = self.drawn_note(grid, pos, snap, bypass);
                    note.id = fresh_note_id(notes);
                    self.held = Some((note.pitch, note.velocity));
                    notes.push(note);
                    self.selected = BTreeSet::from([notes.len() - 1]);
                }
            }
        }
        if response.is_pointer_button_down_on()
            && ui.input(|i| i.pointer.primary_down())
            && let Some(pos) = pointer
        {
            self.held = self.held_at(grid, notes, pos, tool);
        }
        // What is recorded is what is played, not what is moved meanwhile.
        if session.transport.recording {
            self.held = None;
        }

        if matches!(self.drag, Drag::None)
            && let Some(pos) = response.hover_pos()
        {
            match tool {
                Tool::Pointer => {
                    if let Some((i, Edge::Right)) = self.hit(grid, notes, pos) {
                        // With it held, a note not picked yet joins those that are.
                        let several = self.selected.iter().any(|s| *s != i);
                        let stretch = several && keymap::active(ui, Action::NoteStretch) && (self.selected.contains(&i) || keymap::active(ui, Action::AddToSelection));
                        super::cursor::trim(ui.ctx(), true, if stretch { super::cursor::Grip::Stretch } else { super::cursor::Grip::Trim });
                    }
                }
                Tool::Time => ui.ctx().set_cursor_icon(CursorIcon::Text),
                Tool::Pen | Tool::Brush => ui.ctx().set_cursor_icon(CursorIcon::Alias),
                Tool::Erase => ui.ctx().set_cursor_icon(CursorIcon::NoDrop),
                Tool::Slice => ui.ctx().set_cursor_icon(CursorIcon::Cell),
            }
        }

        // Over an empty spot, with no button down, the pen shows the note a click would draw.
        self.ghost = None;
        if tool.draws()
            && matches!(self.drag, Drag::None)
            && !ui.input(|i| i.pointer.any_down())
            && let Some(pos) = response.hover_pos()
            && self.hit(grid, notes, pos).is_none()
        {
            self.ghost = Some(if tool == Tool::Brush { self.brushed(grid, pos, snap) } else { self.drawn_note(grid, pos, snap, bypass) });
        }

        if session.focus.edits()
            && !ui.ctx().wants_keyboard_input()
            && let Some(label) = self.keys(ui, notes, snap, session)
        {
            session.action_label = Some(label.into());
        }

    }

    pub(super) fn paint_rows(&self, painter: &egui::Painter, grid: Rect, meters: &[crate::model::Section], origin: f64) {
        painter.rect_filled(grid, 0.0, theme::bg());
        let rows: Vec<(i32, u8)> = self.rows_in(grid).collect();
        let (view_a, view_b) = self.axis.visible(grid);
        for (i, m) in meters.iter().enumerate() {
            let a = (m.start - origin).max(view_a);
            let b = meters.get(i + 1).map_or(view_b, |n| n.start - origin).min(view_b);
            if b <= a {
                continue;
            }
            let (x0, x1) = (self.axis.x(a).max(grid.left()), self.axis.x(b).min(grid.right()));
            for &(row, pitch) in &rows {
                let y = self.row_y(grid, row as f32);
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
        let folded = self.rows.is_some();
        for &(r, pitch) in &rows {
            let y = self.row_y(grid, r as f32);
            let row = Rect::from_min_size(pos2(grid.left(), y), vec2(grid.width(), self.note_h));
            // Folded, a line under every row, stronger where the next row is in another octave.
            let below = self.pitch_of_row(r + 1);
            if (folded && below / 12 != pitch as i32 / 12) || (!folded && pitch.is_multiple_of(12)) {
                painter.line_segment([row.left_bottom(), row.right_bottom()], Stroke::new(1.0_f32, theme::grid_bar()));
            } else if folded || pitch % 12 == 5 {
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
            // One colour, lighter when selected; a line's gap at its end parts it from a note it meets.
            let body = Rect::from_min_max(r.min, pos2((r.right() - 1.0).max(r.left() + 2.0), r.bottom()));
            painter.rect_filled(body, 0.0, fill);
            if r.width() > 28.0 && self.note_h >= 10.0 {
                painter.with_clip_rect(r.intersect(grid)).text(
                    pos2(r.left() + 3.0, r.center().y),
                    Align2::LEFT_CENTER,
                    self.label(note.pitch),
                    FontId::proportional(9.0),
                    theme::contrast_text(fill),
                );
            }
        }
    }

    /// Paints what Key Filters make of `filtered` notes, each with the pitch it sounds at and its
    /// colour: one they drop veiled and struck through, one they move faintly on the row it sounds
    /// on, outlined and joined to the note by a dashed line.
    pub(super) fn paint_key_filtered(&self, painter: &egui::Painter, grid: Rect, filtered: &[(Note, Option<u8>, Color32)]) {
        for (note, to, color) in filtered {
            let r = self.note_rect(grid, note);
            let Some(pitch) = to else {
                if r.intersects(grid) {
                    painter.rect_filled(r, 0.0, theme::bg().gamma_multiply(0.7));
                    painter.line_segment([pos2(r.left(), r.center().y), pos2(r.right(), r.center().y)], Stroke::new(1.5_f32, theme::arm()));
                }
                continue;
            };
            let heard = self.note_rect(grid, &Note { pitch: *pitch, ..note.clone() });
            if !r.union(heard).intersects(grid) {
                continue;
            }
            painter.rect_filled(heard, 0.0, color.gamma_multiply(0.3));
            let outline = [heard.left_top(), heard.right_top(), heard.right_bottom(), heard.left_bottom(), heard.left_top()];
            painter.add(egui::Shape::dashed_line(&outline, Stroke::new(1.0_f32, *color), 3.0, 2.0));
            let x = r.left() + 1.5;
            let (from, onto) = if heard.center().y < r.center().y { (r.top(), heard.bottom()) } else { (r.bottom(), heard.top()) };
            painter.add(egui::Shape::dashed_line(&[pos2(x, from), pos2(x, onto)], Stroke::new(1.0_f32, *color), 2.0, 2.0));
            if heard.width() > 28.0 && self.note_h >= 10.0 {
                painter.with_clip_rect(heard.intersect(grid)).text(pos2(heard.left() + 3.0, heard.center().y), Align2::LEFT_CENTER, self.label(*pitch), FontId::proportional(9.0), *color);
            }
        }
    }

    pub(super) fn paint_marquee(&self, painter: &egui::Painter, pointer: Option<Pos2>) {
        if let Some(beat) = self.slice_hint {
            let clip = painter.clip_rect();
            super::time_tools::paint_slice(painter, self.axis.x_written(beat), clip.top(), clip.bottom());
        }
        for (x, top, bottom) in &self.cut_marks {
            super::time_tools::paint_slice(painter, *x, top - 2.0, bottom + 2.0);
        }
        if let Drag::Cut { origin } = &self.drag
            && let Some(pos) = pointer
        {
            painter.line_segment([*origin, pos], Stroke::new(1.0_f32, theme::select().gamma_multiply(0.7)));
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
        let rows: Vec<u32> = midi.takes.iter().map(|t| t.id).collect();
        let takes = &midi.takes;
        // Each take's notes, a line each by pitch, lit where the comp picks them.
        let paint = |painter: &egui::Painter, lane: Rect, take: u32, segments: &[(f64, f64)]| {
            let Some(take) = takes.iter().find(|t| t.id == take) else { return };
            let (lo, hi) = take.notes.iter().fold((127u8, 0u8), |(lo, hi), n| (lo.min(n.pitch), hi.max(n.pitch)));
            let span = (hi.saturating_sub(lo) as f32).max(1.0);
            for n in &take.notes {
                let x0 = axis.x_written(n.start);
                let x1 = axis.x_written(n.end()).max(x0 + 2.0);
                if x1 < lane.left() || x0 > lane.right() {
                    continue;
                }
                let y = lane.bottom() - 3.0 - (n.pitch - lo) as f32 / span * (lane.height() - 6.0);
                painter.line_segment([pos2(x0.max(lane.left()), y), pos2(x1.min(lane.right()), y)], Stroke::new(2.0_f32, theme::text_dim().gamma_multiply(0.7)));
                for &(a, b) in segments {
                    let (from, to) = (n.start.max(a), n.end().min(b));
                    if to > from {
                        let (fx, tx) = (axis.x_written(from).max(lane.left()), axis.x_written(to).max(axis.x_written(from) + 2.0).min(lane.right()));
                        painter.line_segment([pos2(fx, y), pos2(tx, y)], Stroke::new(2.0_f32, color));
                    }
                }
            }
        };
        match self.takes.show(ui, rect, &rows, &midi.comp, color, snap, bypass, range, axis, &paint) {
            Some((take, a, b)) => {
                midi.comp_range(take, a, b);
                true
            }
            None => false,
        }
    }

    /// The note the mouse, held down at `pos`, has in hand, to be heard: the one it moves or draws,
    /// or before it has moved, the one it is on or would draw. Of several moved, the one grabbed.
    fn held_at(&self, grid: Rect, notes: &[Note], pos: Pos2, tool: Tool) -> Option<(u8, f32)> {
        let of = |n: &Note| (n.pitch, n.velocity);
        match &self.drag {
            Drag::Move { primary, items, .. } => notes.iter().find(|n| n.id == items[*primary].id).map(of),
            Drag::Resize { primary, items } if tool == Tool::Pen => notes.iter().find(|n| n.id == items[*primary].id).map(of),
            Drag::Brush { .. } => self.hit(grid, notes, pos).map(|(i, _)| of(&notes[i])),
            Drag::None if tool == Tool::Pointer || tool.draws() => match self.hit(grid, notes, pos) {
                Some((i, Edge::Body)) => Some(of(&notes[i])),
                None if tool.draws() => Some(of(&self.drawn_note(grid, pos, Snap::Off, true))),
                _ => None,
            },
            _ => None,
        }
    }

    /// What the mouse has the roll's track play now: the key held down on the keyboard in `keys`,
    /// or the note in hand on the grid (see `interact`). A click is heard for `HEARD` at least, and
    /// the same pitch pressed again before that is over starts anew.
    pub(super) fn played(&mut self, ui: &mut Ui, keys: Rect, grid: Rect) -> Option<(u8, f32)> {
        let response = ui.interact(keys, ui.id().with("roll_keys"), egui::Sense::click_and_drag());
        super::widgets::name_area(&response, "Piano keys");
        let key = (response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down()))
            .then(|| response.interact_pointer_pos())
            .flatten()
            .map(|pos| (self.y_pitch(grid, pos.y.clamp(grid.top(), grid.bottom() - 1.0)).clamp(0, 127) as u8, super::piano::VELOCITY));
        let (now, pressed) = ui.input(|i| (i.time, i.pointer.primary_pressed()));
        self.heard = match (key.or(self.held.take()), self.heard) {
            (Some(_), Some(_)) if pressed => None,
            (Some((pitch, _)), Some(heard)) if heard.0 == pitch => Some(heard),
            (Some((pitch, velocity)), _) => Some((pitch, velocity, now + HEARD)),
            (None, heard) => heard.filter(|(.., until)| now < *until),
        };
        if self.heard.is_some() || pressed {
            ui.ctx().request_repaint();
        }
        self.heard.map(|(pitch, velocity, _)| (pitch, velocity))
    }

    /// Lights the key of `pitch` on the keyboard in `keys`.
    pub(super) fn paint_played(&self, ui: &Ui, keys: Rect, grid: Rect, pitch: u8) {
        let key = Rect::from_min_size(pos2(keys.left(), self.pitch_y(grid, pitch)), vec2(keys.width(), self.note_h));
        ui.painter_at(keys).rect_filled(key.shrink2(vec2(0.0, 0.5)), 0.0, theme::accent().gamma_multiply(0.6));
    }

    pub(super) fn keyboard(&self, ui: &mut Ui, rect: Rect, grid: Rect, scale: Option<crate::model::Scale>) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::panel());
        if self.rows.is_some() {
            // Folded, every row is named: what the instrument plays there, or the note.
            for (row, pitch) in self.rows_in(grid) {
                let r = Rect::from_min_size(pos2(rect.left(), self.row_y(grid, row as f32)), vec2(rect.width(), self.note_h));
                let shade = if is_black(pitch) { Color32::from_gray(60) } else { Color32::from_gray(190) };
                painter.rect_filled(r.shrink2(vec2(0.0, 0.5)), 0.0, shade);
                if let Some(s) = scale.filter(|s| s.contains(pitch)) {
                    let mark = Rect::from_min_max(pos2(rect.right() - 4.0, r.top() + 1.0), pos2(rect.right() - 1.0, r.bottom() - 1.0));
                    painter.rect_filled(mark, 0.0, if s.is_root(pitch) { theme::accent() } else { theme::accent().gamma_multiply(0.7) });
                }
                if self.note_h >= 8.0 {
                    let text = if is_black(pitch) { Color32::from_gray(225) } else { Color32::from_gray(40) };
                    let size = (self.note_h - 2.0).min(10.0);
                    painter.with_clip_rect(r).text(pos2(r.left() + 3.0, r.center().y), Align2::LEFT_CENTER, self.label(pitch), FontId::proportional(size), text);
                }
            }
            painter.line_segment([rect.right_top(), rect.right_bottom()], Stroke::new(1.0_f32, theme::separator()));
            return;
        }
        for (row, pitch) in self.rows_in(grid) {
            let y = self.row_y(grid, row as f32);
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

    /// The lane of what `lane` says each note has, a bar at its start: its velocity from the foot up, its
    /// pan from the middle up or down. A bar grabbed is held until it is let go, wherever the pointer goes, and
    /// that of a selected note takes the others selected along; dragging from beside the bars draws the
    /// values across them, only of the selected notes when some are. With the shortcut held they go by how high in its chord each is (see `share`). What layers play shows as rings.
    pub(super) fn value_lane(&mut self, ui: &mut Ui, rect: Rect, lane: NoteLane, notes: &mut [Note], color_of: &dyn Fn(usize) -> Color32, results: &[(LayerResult, Color32)]) -> Option<&'static str> {
        let response = ui.interact(rect, ui.id().with(lane.key()), Sense::click_and_drag());
        super::widgets::name_area(&response, lane.label());
        let (zero, reach) = match lane {
            NoteLane::Velocity => (rect.bottom() - 3.0, rect.height() - 6.0),
            NoteLane::Pan => (rect.center().y, rect.height() / 2.0 - 3.0),
        };
        let y = |n: &Note| zero - lane.of(n) * reach;
        let mut changed = false;
        let mut set = |n: &mut Note, value: f32| {
            let was = lane.of(n);
            lane.set(n, value);
            changed |= lane.of(n) != was;
        };
        let near = |axis: &TimeAxis, n: &Note, x: f32| (axis.x_written(n.start) - x).abs() <= 4.0;
        let ramped = keymap::active(ui, Action::NoteRamp);
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            // The bar whose end is nearest, one of a picked note first where there are several.
            let off = |i: usize| (y(&notes[i]) - origin.y).abs();
            let under = (0..notes.len()).filter(|i| near(&self.axis, &notes[*i], origin.x));
            let grabbed = under.clone().min_by(|a, b| (!self.selected.contains(a), off(*a)).partial_cmp(&(!self.selected.contains(b), off(*b))).unwrap_or(std::cmp::Ordering::Equal));
            let held: BTreeSet<usize> = match grabbed {
                _ if ramped && self.selected.len() > 1 => self.selected.clone(),
                Some(i) if ramped => note_ops::chord_of(notes, i),
                Some(i) if self.selected.contains(&i) => self.selected.clone(),
                // A chord's bars that end together are one to the eye.
                Some(i) => under.filter(|k| (y(&notes[*k]) - y(&notes[i])).abs() < 1.0).collect(),
                None => BTreeSet::new(),
            };
            self.together = (!held.is_empty()).then(|| Together { from_y: origin.y, was: held.iter().map(|i| notes[*i].clone()).collect() });
        }
        if response.dragged_by(egui::PointerButton::Primary)
            && let (Some(together), Some(pos)) = (&self.together, response.interact_pointer_pos())
        {
            // Looked at all through the drag, so it can be pressed or let go on the way.
            let by = (together.from_y - pos.y) / reach;
            let ramp = if ramped { note_ops::ramp(&together.was) } else { Vec::new() };
            for n in notes.iter_mut() {
                if let Some(k) = together.was.iter().position(|w| w.id == n.id) {
                    let share = if ramped { ramp[k].map_or(0.0, |place| lane.share(place)) } else { 1.0 };
                    let value = lane.of(&together.was[k]) + by * share;
                    set(n, if lane == NoteLane::Pan && value.abs() < 0.04 { 0.0 } else { value });
                }
            }
        } else if (response.dragged_by(egui::PointerButton::Primary) || response.clicked())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let value = (zero - pos.y) / reach;
            // Close to the middle is the middle.
            let value = if lane == NoteLane::Pan && value.abs() < 0.04 { 0.0 } else { value };
            for (i, n) in notes.iter_mut().enumerate() {
                if (self.selected.is_empty() || self.selected.contains(&i)) && near(&self.axis, n, pos.x) {
                    set(n, value);
                }
            }
        }
        if !response.dragged() {
            self.together = None;
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::panel_dark());
        painter.line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0_f32, theme::separator()));
        if lane == NoteLane::Pan {
            painter.hline(rect.x_range(), zero, Stroke::new(1.0_f32, theme::separator()));
        }
        let foot = if lane == NoteLane::Pan { zero } else { rect.bottom() };
        for (i, n) in notes.iter().enumerate() {
            let x = self.axis.x_written(n.start);
            if x < rect.left() - 4.0 || x > rect.right() + 4.0 {
                continue;
            }
            let c = if self.selected.contains(&i) { theme::select() } else { color_of(i) };
            painter.line_segment([pos2(x + 1.5, foot), pos2(x + 1.5, y(n))], Stroke::new(3.0_f32, c.gamma_multiply(0.7)));
            painter.circle_filled(pos2(x + 1.5, y(n)), 3.0, c);
        }
        super::note_layers::paint_lane_results(&painter, rect, &self.axis, results, &y);
        if lane == NoteLane::Pan
            && let Some(pos) = response.hover_pos()
            && let Some(n) = notes.iter().find(|n| near(&self.axis, n, pos.x))
        {
            let text = match n.pan {
                p if p.abs() < 1e-4 => "Centre".to_string(),
                p if p < 0.0 => format!("{:.0}% left", -p * 100.0),
                p => format!("{:.0}% right", p * 100.0),
            };
            painter.text(pos2(pos.x + 8.0, rect.top() + 3.0), Align2::LEFT_TOP, text, FontId::proportional(10.0), theme::text());
        }
        changed.then_some(match lane {
            NoteLane::Velocity => "Note Velocity",
            NoteLane::Pan => "Note Pan",
        })
    }

    /// Where a note's curve of `kind` goes: the rect the lane editor lays it out in. Pitch follows the
    /// rows, so a slide goes through the notes it passes; pressure and timbre rise from the note's foot
    /// over a few rows.
    fn curve_area(&self, grid: Rect, note: &Note, kind: ExpressionKind) -> Rect {
        use super::automation::PAD;
        let r = self.note_rect(grid, note);
        let (x0, x1) = (r.left(), r.right().max(r.left() + 1.0));
        match kind {
            ExpressionKind::Pitch => {
                let (lo, hi) = kind.range();
                let (top, bottom) = (self.pitch_cy(grid, note.pitch as f32 + hi), self.pitch_cy(grid, note.pitch as f32 + lo));
                Rect::from_x_y_ranges(x0..=x1, top - PAD..=bottom + PAD)
            }
            _ => {
                let height = (self.note_h * 3.0).max(36.0);
                Rect::from_x_y_ranges(x0..=x1, r.bottom() - height - PAD..=r.bottom() + PAD)
            }
        }
    }

    /// How far up its area each value of a note's curve is: evenly, but for the pitch where the roll is
    /// folded, whose rows are any number of semitones apart. There each row shown is where it is, and
    /// the pitches between two are spread between them.
    fn curve_places(&self, note: &Note, kind: ExpressionKind) -> Vec<[f32; 2]> {
        let mut places = super::automation::EVEN.to_vec();
        if let (ExpressionKind::Pitch, Some(rows)) = (kind, &self.rows) {
            let own = note.pitch as f32;
            let (lo, hi) = kind.range();
            let (foot, top) = (self.row_of(own + lo), self.row_of(own + hi));
            let between = rows.iter().rev().map(|p| *p as f32).filter(|p| *p > own + lo && *p < own + hi);
            places.splice(1..1, between.map(|p| [kind.normalize(p - own), (foot - self.row_of(p)) / (foot - top)]));
        }
        places
    }

    /// Where a note's curve of `kind` passes at `at`, a fraction of the note.
    fn curve_pos(&self, grid: Rect, note: &Note, kind: ExpressionKind, at: f32, normalized: f32) -> Pos2 {
        use super::automation::PAD;
        let rect = self.curve_area(grid, note, kind);
        let y = match kind {
            ExpressionKind::Pitch => {
                let (lo, hi) = kind.range();
                self.pitch_cy(grid, note.pitch as f32 + lo + normalized * (hi - lo))
            }
            _ => rect.bottom() - PAD - normalized * (rect.height() - PAD * 2.0),
        };
        pos2(rect.left() + at * rect.width(), y)
    }

    /// A note's curve of `kind` as a line across it.
    pub(super) fn curve_line(&self, grid: Rect, note: &Note, kind: ExpressionKind) -> Vec<Pos2> {
        let n = ((self.axis.width(note.length).abs() / 3.0) as usize).clamp(2, 96);
        (0..=n).map(|k| k as f32 / n as f32).map(|f| self.curve_pos(grid, note, kind, f, kind.normalize(note.expression(kind, f)))).collect()
    }

    /// The handle a note without a curve shows while it is hovered or selected, inside its right
    /// end at rest, for pulling a curve out of it.
    fn curve_handle(&self, grid: Rect, note: &Note, kind: ExpressionKind) -> Option<Pos2> {
        let r = self.note_rect(grid, note);
        let zone = (r.width() / 3.0).min(6.0);
        let rest = self.curve_pos(grid, note, kind, 1.0, kind.normalize(kind.rest()));
        (r.width() > 20.0).then(|| pos2(r.right() - zone - HANDLE_R - 2.0, rest.y.min(r.bottom() - HANDLE_R)))
    }

    /// How near `pos` is to note `i`'s curve of `kind`: its points or its line, or for a note
    /// without one that is hovered or selected, its handle.
    fn curve_distance(&self, grid: Rect, notes: &[Note], i: usize, kind: ExpressionKind, pos: Pos2) -> f32 {
        let note = &notes[i];
        let curve = note.curve(kind);
        if curve.is_empty() {
            let active = self.selected.contains(&i) || self.note_rect(grid, note).contains(pos) && self.hit(grid, notes, pos).is_none_or(|h| h.0 == i);
            return self.curve_handle(grid, note, kind).filter(|_| active).map_or(f32::MAX, |h| h.distance(pos));
        }
        let points = curve.iter().map(|p| self.curve_pos(grid, note, kind, p.beat as f32, p.value).distance(pos)).fold(f32::MAX, f32::min);
        let line = self.curve_line(grid, note, kind).windows(2).map(|w| distance_to_segment(pos, w[0], w[1])).fold(f32::MAX, f32::min);
        // The Bezier handles of the curve being edited are part of it, wherever they are pulled to.
        let handles = if self.curve_note == Some(note.id) {
            super::automation::handles(curve).map(|(at, value)| self.curve_pos(grid, note, kind, at as f32, value).distance(pos)).fold(f32::MAX, f32::min)
        } else {
            f32::MAX
        };
        points.min(line + 2.0).min(handles)
    }

    /// The chosen expression's curve over every note, the one nearest the pointer edited as
    /// automation is: drag a point to move it, click or drag the line to add one, alt-click one to
    /// delete it, alt-drag a segment to bend it, right-click one for its shape. A note without a
    /// curve pulls one out of the handle at its end; right-clicking the line clears it. Returns what
    /// was done. Only drawn, not edited, unless `editable`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn curves(&mut self, ui: &mut Ui, grid: Rect, notes: &mut [Note], kind: ExpressionKind, snap: crate::session::Snap, editable: bool, color_of: &dyn Fn(usize) -> Color32) -> Option<String> {
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|p| grid.contains(*p));
        if !editable {
            self.curve_note = None;
        } else if !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) && !super::widgets::popup_open(ui.ctx()) {
            // A point's menu keeps its note's curve while the pointer goes over to it, and a drag
            // keeps it until the lane has seen the button let go, wherever that is.
            let nearest = pointer
                .and_then(|p| {
                    (0..notes.len())
                        .filter(|&i| {
                            let r = self.note_rect(grid, &notes[i]);
                            p.x >= r.left() - 6.0 && p.x <= r.right() + 6.0
                        })
                        .map(|i| (i, self.curve_distance(grid, notes, i, kind, p)))
                        .filter(|(_, d)| *d <= HANDLE_R + 4.0)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                })
                .map(|(i, _)| notes[i].id);
            // Otherwise the curve being edited stays while the pointer is over its lane, so its
            // handles can be reached wherever they are pulled to.
            let staying = self.curve_note.filter(|id| {
                notes.iter().find(|n| n.id == *id).is_some_and(|n| pointer.is_some_and(|p| self.curve_area(grid, n, kind).expand(HANDLE_R).contains(p)))
            });
            // Editing expression, a click on a note works on its curve, wherever on it.
            let under = pointer.and_then(|p| self.hit(grid, notes, p)).map(|h| notes[h.0].id);
            self.curve_note = nearest.or(staying).or(under);
        }
        let active = self.curve_note.and_then(|id| notes.iter().position(|n| n.id == id));

        let painter = ui.painter_at(grid);
        let hover = pointer;
        for (i, note) in notes.iter().enumerate() {
            let r = self.note_rect(grid, note);
            if r.left() > grid.right() || r.right() < grid.left() || Some(i) == active {
                continue;
            }
            let color = light(color_of(i));
            if note.curve(kind).is_empty() {
                let shown = self.selected.contains(&i) || hover.is_some_and(|p| r.contains(p));
                if let Some(h) = self.curve_handle(grid, note, kind).filter(|_| shown) {
                    painter.circle_filled(h, HANDLE_R, color.gamma_multiply(0.35));
                }
                continue;
            }
            let line = self.curve_line(grid, note, kind);
            painter.add(egui::Shape::line(line.clone(), Stroke::new(3.0_f32, Color32::from_black_alpha(120))));
            painter.add(egui::Shape::line(line, Stroke::new(1.5_f32, color)));
            for p in note.curve(kind) {
                painter.circle_filled(self.curve_pos(grid, note, kind, p.beat as f32, p.value), 2.5, color);
            }
        }

        let i = active?;
        let (rect, places) = (self.curve_area(grid, &notes[i], kind), self.curve_places(&notes[i], kind));
        let note = &mut notes[i];
        let rest = kind.normalize(kind.rest());
        // Pulling a curve out of a note without one starts it at rest.
        if note.curve(kind).is_empty() && ui.input(|i| i.pointer.primary_pressed()) {
            note.curve_mut(kind).push(crate::model::AutomationPoint::new(0.0, rest));
        }
        let axis = TimeAxis::at(rect.left(), 0.0, rect.width());
        // The song's grid, in fractions of the note.
        let snap = match snap {
            crate::session::Snap::Grid(g) => crate::session::Snap::Grid(g / note.length.max(1e-9)),
            off => off,
        };
        let step = (kind == ExpressionKind::Pitch).then(|| kind.normalize(1.0) - kind.normalize(0.0));
        let lane = super::automation::Lane { places: &places, bars: None, step, beats: (0.0, 1.0), fill: false, adds: true };
        let color = light(color_of(i));
        let id = ui.id().with("note_curve");
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(grid));
        child.set_clip_rect(grid.intersect(ui.clip_rect()));
        let mut param = kind.param();
        param.value = rest;
        let response = super::automation::edit_points(&mut child, rect, id, note.curve_mut(kind), &param, &axis, snap, color, &lane, true);
        let on_point = |n: &Note, p: Pos2| n.curve(kind).iter().any(|q| self.curve_pos(grid, n, kind, q.beat as f32, q.value).distance(p) <= 6.0);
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
        if note.curve(kind).is_empty()
            && let Some(h) = self.curve_handle(grid, note, kind)
        {
            ui.painter_at(grid).circle_filled(h, HANDLE_R + 1.0, color);
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        if cleared {
            Some(format!("Clear {}", kind.label()))
        } else {
            response.changed().then(|| format!("Edit {}", kind.label()))
        }
    }

    fn keys(&mut self, ui: &mut Ui, notes: &mut Vec<Note>, snap: crate::session::Snap, session: &mut Session) -> Option<&'static str> {
        let pressed = |action| ui.input_mut(|i| keymap::pressed(i, action));
        let selected: BTreeSet<u32> = self.selected.iter().filter_map(|i| notes.get(*i)).map(|n| n.id).collect();
        let grid = steps(snap);
        if pressed(Action::NoteFold) {
            self.fold_toggle = true;
        }
        let asked = LayerKind::ALL.into_iter().find_map(|kind| {
            let layer = pressed(Action::AddLayer(kind));
            (layer || pressed(Action::EditNotes(kind))).then_some((kind, layer))
        });
        if let Some((kind, layer)) = asked {
            let inside = |n: &Note| self.time.is_none_or(|(a, b)| n.start >= a - 1e-9 && n.start < b - 1e-9);
            let chosen: Vec<&Note> = notes.iter().filter(|n| (selected.is_empty() || selected.contains(&n.id)) && inside(n)).collect();
            // A selected time range is the span, whatever notes are in it.
            let span = self.time.filter(|(a, b)| b > a).map(|(a, b)| (a.max(0.0), b)).or_else(|| {
                let start = chosen.iter().map(|n| n.start).fold(f64::MAX, f64::min);
                let end = chosen.iter().map(|n| n.end()).fold(f64::MIN, f64::max);
                (start < end).then(|| ((start / grid).floor() * grid, ((end / grid).ceil() * grid).max(start + grid)))
            });
            self.asked = span.map(|span| super::note_layers::Asked { kind, layer, span, grid, notes: chosen.iter().map(|n| n.id).collect(), picked: !selected.is_empty(), ranged: self.time.is_some() });
            return None;
        }
        // What has nothing to work on here is left for the arranger (see `Focus::Clip`).
        let picked = !self.selected.is_empty();
        if picked && let Some(cut) = [(Action::RangeCopy, false), (Action::RangeCut, true)].into_iter().find(|(action, _)| pressed(*action)).map(|(_, cut)| cut) {
            let mut copied: Vec<Note> = self.selected.iter().map(|i| notes[*i].clone()).collect();
            let first = copied.iter().map(|n| n.start).fold(f64::MAX, f64::min);
            let from = snap.floor(first + 1e-9, false);
            copied.iter_mut().for_each(|n| n.start -= from);
            let count = if copied.len() == 1 { "1 note".to_string() } else { format!("{} notes", copied.len()) };
            session.status = Some((format!("{} {count}", if cut { "Cut" } else { "Copied" }), std::time::Instant::now()));
            session.keep_notes(NoteBoard(copied));
            if cut {
                notes.retain(|n| !selected.contains(&n.id));
                self.selected.clear();
                return Some("Cut Notes");
            }
            return None;
        }
        if let Some(NoteBoard(copied)) = &session.note_clipboard
            && pressed(Action::RangePaste)
        {
            let (at, base) = (snap.floor(self.paste_at + 1e-9, false).max(0.0), notes.len());
            for n in copied {
                notes.push(Note { id: fresh_note_id(notes), start: n.start + at, ..n.clone() });
            }
            self.selected = (base..notes.len()).collect();
            if let Some(n) = notes.get(base) {
                self.reveal(self.grid, n.pitch as f32);
            }
            return Some("Paste Notes");
        }
        let (delete, dup, escape) = (picked && pressed(Action::NoteDelete), picked && pressed(Action::NoteDuplicate), picked && pressed(Action::NoteDeselect));
        let all = pressed(Action::NoteSelectAll);
        let (up, down, octave_up, octave_down, left, right) = (
            pressed(Action::NoteUp),
            pressed(Action::NoteDown),
            pressed(Action::OctaveUp),
            pressed(Action::OctaveDown),
            pressed(Action::NoteEarlier),
            pressed(Action::NoteLater),
        );
        if delete {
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
        if dup {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_on_the_notes_is_the_same_pitch_folded_or_not() {
        let grid = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 300.0));
        let all = PianoRoll { scroll_y: 700.0, ..Default::default() };
        let folded = PianoRoll { rows: Some(vec![67, 64, 60, 55]), ..Default::default() };
        for y in [0.5, 13.0, 25.0, 40.0] {
            for roll in [&all, &folded] {
                assert!((roll.y_at(grid, roll.pitch_at(grid, y)) - y).abs() < 1e-3, "{y}");
            }
        }
        // A quarter down the row of 64, it is there in both.
        let pitch = folded.pitch_at(grid, 15.0);
        assert!((pitch - 64.25).abs() < 1e-4, "{pitch}");
        assert!((all.y_at(grid, pitch) - (all.pitch_y(grid, 64) + 3.0)).abs() < 1e-3);
    }

    #[test]
    fn folded_rows_map_both_ways_and_drags_move_by_rows() {
        let mut roll = PianoRoll::default();
        assert_eq!((roll.row_count(), roll.row_of(60.0), roll.pitch_of_row(67)), (128, 67.0, 60));
        roll.rows = Some(vec![72, 67, 64, 60, 48]);
        assert_eq!(roll.row_count(), 5);
        assert_eq!((roll.row_of(67.0), roll.pitch_of_row(1)), (1.0, 67));
        assert_eq!(roll.row_of(62.0), 2.5, "a slide between two rows passes between them");
        assert_eq!(roll.row_of(74.0), -2.0, "beyond the ends, a row a semitone");
        assert_eq!((roll.pitch_of_row(-3), roll.pitch_of_row(99)), (72, 48), "rows past the ends are the ends");
        // A note dragged two rows down from 67 lands on 60, not on 65; the pointer's row is its pitch.
        let row = |pitch: u8| roll.row_of(pitch as f32).round() as i32;
        assert_eq!(roll.pitch_of_row(row(67) + 2), 60);
        let grid = Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 300.0));
        assert_eq!(roll.y_pitch(grid, roll.row_y(grid, 3.0) + roll.note_h * 0.5), 60);
    }
    use crate::model::{AutomationPoint, AutomationShape};

    /// One frame of the curves over `notes` with the pointer at `at`; says whose curve is edited.
    fn hover(ctx: &egui::Context, roll: &mut PianoRoll, notes: &mut [Note], grid: Rect, at: Pos2) -> Option<u32> {
        let input = egui::RawInput { screen_rect: Some(grid), events: vec![egui::Event::PointerMoved(at)], ..Default::default() };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                roll.curves(ui, grid, notes, ExpressionKind::Pressure, crate::session::Snap::Off, true, &|_| Color32::WHITE);
            });
        });
        roll.curve_note
    }

    #[test]
    fn a_curve_stays_edited_on_the_way_to_a_handle_pulled_far_from_it() {
        let ctx = egui::Context::default();
        let grid = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut roll = PianoRoll::default();
        let mut end = AutomationPoint::new(1.0, 0.9);
        end.shape = AutomationShape::Bezier;
        // The first handle pulled up to the top, just after the start, far from the line below it.
        end.handles[0] = [0.1, 0.8];
        let mut notes = vec![Note { id: 1, pressure: vec![AutomationPoint::new(0.0, 0.2), end], ..Note::new(120, 1.0, 4.0, 0.8) }];
        let kind = ExpressionKind::Pressure;
        let from = roll.curve_pos(grid, &notes[0], kind, 1.0, 0.9);
        let to = roll.curve_pos(grid, &notes[0], kind, 0.1, 1.0);
        let line = roll.curve_line(grid, &notes[0], kind);
        let gap = (0..=10).map(|k| from.lerp(to, k as f32 / 10.0)).map(|p| line.windows(2).map(|w| distance_to_segment(p, w[0], w[1])).fold(f32::MAX, f32::min)).fold(0.0, f32::max);
        assert!(gap > 15.0, "the way to the handle leaves the line: {gap}");
        assert_eq!(hover(&ctx, &mut roll, &mut notes, grid, from), Some(1), "the end point picks the curve");
        for k in 1..=10 {
            let at = from.lerp(to, k as f32 / 10.0);
            assert_eq!(hover(&ctx, &mut roll, &mut notes, grid, at), Some(1), "step {k} at {at:?} lost the curve");
        }
        assert_eq!(hover(&ctx, &mut roll, &mut notes, grid, pos2(700.0, 500.0)), None, "away from its lane, it lets go");
    }

    #[test]
    fn a_pitch_curve_goes_through_the_rows_shown_and_is_edited_where_it_is_drawn() {
        let grid = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let kind = ExpressionKind::Pitch;
        let note = Note { id: 1, slide: vec![AutomationPoint::new(0.0, 0.5), AutomationPoint::new(1.0, kind.normalize(-3.0))], ..Note::new(65, 1.0, 4.0, 0.8) };
        // D minor's rows, and only a few that are far apart.
        let minor: Vec<u8> = (0..128u8).rev().filter(|p| [2, 4, 5, 7, 9, 10, 0].contains(&(p % 12))).collect();
        for rows in [None, Some(minor), Some(vec![77, 65, 62, 50])] {
            let folded = rows.is_some();
            let mut roll = PianoRoll { rows, note_h: 20.0, ..Default::default() };
            roll.scroll_y = roll.row_of(65.0) * 20.0 - 300.0;
            let middle = |pitch: u8| roll.note_rect(grid, &Note::new(pitch, 1.0, 1.0, 0.8)).center().y;
            for pitch in [77u8, 65, 62, 50] {
                let at = roll.curve_pos(grid, &note, kind, 0.5, kind.normalize(pitch as f32 - 65.0)).y;
                assert!((at - middle(pitch)).abs() < 0.01, "{folded}: {pitch} at {at}, its row at {}", middle(pitch));
            }
            // Halfway from one row to the next, halfway between them.
            let half = roll.curve_pos(grid, &note, kind, 0.5, kind.normalize(-1.5)).y;
            let around = if roll.row_of(64.0) == roll.row_of(65.0) + 1.0 && folded { (middle(64), middle(62), 0.25) } else { (middle(65), middle(62), 0.5) };
            assert!((half - (around.0 + (around.1 - around.0) * around.2)).abs() < 0.01, "{folded}: {half} between {around:?}");
            // A point pressed and pulled about is where the pointer is, at every height.
            let ctx = egui::Context::default();
            let frame = |roll: &mut PianoRoll, notes: &mut Vec<Note>, events: Vec<egui::Event>| {
                let input = egui::RawInput { screen_rect: Some(grid), events, ..Default::default() };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                        roll.curves(ui, grid, notes, kind, crate::session::Snap::Off, true, &|_| Color32::WHITE);
                    });
                });
            };
            let mut notes = vec![note.clone()];
            let from = roll.curve_pos(grid, &note, kind, 1.0, kind.normalize(-3.0));
            let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(&mut roll, &mut notes, vec![egui::Event::PointerMoved(from)]);
            frame(&mut roll, &mut notes, vec![egui::Event::PointerMoved(from)]);
            frame(&mut roll, &mut notes, vec![press(from, true)]);
            for pitch in [77u8, 62, 50, 65] {
                let to = pos2(from.x, roll.row_y(grid, roll.row_of(pitch as f32)) + roll.note_h * 0.5);
                frame(&mut roll, &mut notes, vec![egui::Event::PointerMoved(to)]);
                let value = notes[0].slide.last().unwrap().value;
                assert!((value - kind.normalize(pitch as f32 - 65.0)).abs() < 1e-5, "{folded}: pulled onto {pitch}: {value}");
                assert!((roll.curve_pos(grid, &notes[0], kind, 1.0, value).y - to.y).abs() <= 0.51, "{folded}: {pitch}");
            }
        }
    }
}
