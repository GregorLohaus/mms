//! A row of steps in a device's editor (`model::pattern::Row`): the buttons it has whatever its
//! steps are, and the graph of them, each a column as wide as it is heard, with lanes for what
//! each step is.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Response, Sense, Stroke, Ui, pos2, vec2};

use super::axis::{SongTime, Steps};
use super::widgets::Table;
use super::{theme, widgets};
use crate::model::{Groove, Pattern, Row, Track, Uid};
use crate::session::Session;

/// The column of the lanes' names, left of the first step.
const NAMES_W: f32 = 82.0;

pub fn pattern(track: &Track, device: Uid) -> Option<Pattern> {
    track.devices.iter().find(|d| d.id == device).and_then(|d| d.pattern)
}

pub fn set_pattern(track: &mut Track, device: Uid, session: &mut Session, pattern: Pattern) {
    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device)
        && d.pattern != Some(pattern)
    {
        d.pattern = Some(pattern);
        session.action_label.get_or_insert_with(|| "Edit Pattern".into());
    }
}

/// The buttons for a row's length and for moving its steps, in cells of a row of the table.
pub fn tools<R: Row>(ui: &mut Ui, row: &mut R, color: Color32, session: &mut Session) {
    let mut done = |label: &str| session.action_label = Some(label.into());
    let mut length = row.length();
    widgets::number_cell(ui, egui::DragValue::new(&mut length).range(1..=R::MOST).suffix(" steps").speed(0.2)).on_hover_text("Drag or type how many steps it plays before it starts again");
    for n in [8, 12, 16, 24, 32, 64].into_iter().filter(|n| *n <= R::MOST) {
        if widgets::segment_in(ui, length == n, n.to_string(), color).on_hover_text(format!("{n} steps")).clicked() {
            length = n;
        }
    }
    if length != row.length() {
        row.set_length(length);
        done("Pattern Length");
    }
    if ui.add_enabled_ui(length * 2 <= R::MOST, |ui| widgets::segment(ui, false, "×2")).inner.on_hover_text("Twice as long, the steps there played again in the new half").clicked() {
        row.double();
        done("Double Pattern");
    }
    for (label, tip, by) in [("◀", "Move every step one earlier", -1), ("▶", "Move every step one later", 1)] {
        if widgets::segment(ui, false, label).on_hover_text(tip).clicked() {
            row.shift(by);
            done("Shift Pattern");
        }
    }
}

/// What a lane shows of each step, and how the pointer changes it.
#[derive(Clone, Copy)]
pub enum Shows {
    /// On or off (1 or 0), a click switching it.
    Dot,
    /// A block as strong as `levels` has it for what the step is, a click making that `next` of it.
    Block { color: Color32, levels: &'static [f32], next: &'static [i32] },
    /// A bar from `from` to what the step is, dragged between `low` and `high` in steps of `every`,
    /// across as many steps as the pointer goes over; a double click makes it `rest`, and anything
    /// else is written on it as `text` has it.
    Bar { low: i32, high: i32, from: i32, rest: i32, every: i32, text: fn(i32) -> String },
}

pub struct Lane<'a> {
    pub name: &'a str,
    pub shows: Shows,
}

impl Lane<'_> {
    fn height(&self) -> f32 {
        match self.shows {
            Shows::Dot => 16.0,
            Shows::Block { .. } => 15.0,
            Shows::Bar { .. } => 38.0,
        }
    }
}

/// Step `step` of lane `lane` made `value` by the pointer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Edit {
    pub lane: usize,
    pub step: usize,
    pub value: i32,
}

/// How a row plays: each of its `count` steps `beats` long, swinging by itself as `own` and then
/// as the song does at `at`.
pub struct Timing<'a> {
    pub song: &'a SongTime,
    pub at: f64,
    pub count: usize,
    pub beats: f64,
    pub own: Groove,
}

/// The graph of a row of steps: a picture of the caller's above, the lanes under it.
pub struct Graph<'a> {
    pub painter: egui::Painter,
    pub response: Response,
    /// Where each step is across it.
    pub steps: Steps,
    /// The room over the lanes, right of the names.
    pub above: Rect,
    count: usize,
    lanes: &'a [Lane<'a>],
    ctx: egui::Context,
}

impl<'a> Graph<'a> {
    /// Across `table`, with a picture `above` tall over `lanes`.
    pub fn new(table: &mut Table<'_>, above: f32, lanes: &'a [Lane<'a>], timing: &Timing<'_>) -> Self {
        let bars = lanes.iter().any(|l| matches!(l.shows, Shows::Bar { .. }));
        let height = above + lanes.iter().map(Lane::height).sum::<f32>();
        let (painter, response) = table.graph("Steps", height, if bars { Sense::click_and_drag() } else { Sense::click() });
        let rect = response.rect;
        let left = rect.left() + NAMES_W;
        let steps = Steps::new(timing.song, timing.at, left, rect.right(), timing.count, timing.beats.max(1e-3), timing.own);
        let above = Rect::from_min_max(pos2(left, rect.top()), pos2(rect.right(), rect.top() + above));
        Self { painter, response, steps, above, count: timing.count, lanes, ctx: table.ui().ctx().clone() }
    }

    /// Step `step`'s place across it.
    pub fn span(&self, step: usize) -> (f32, f32) {
        (self.steps.x(step), self.steps.x(step + 1))
    }

    /// The steps' lines, beats stronger, and the step `playing` lit.
    pub fn lines(&self, playing: Option<usize>) {
        let rect = self.response.rect;
        self.steps.draw(&self.painter, Rect::from_min_max(pos2(self.above.left(), rect.top()), rect.max));
        if let Some(step) = playing {
            let (a, b) = self.span(step);
            self.painter.rect_filled(Rect::from_x_y_ranges(a..=b, rect.y_range()), 0.0, theme::text().gamma_multiply(0.08));
            self.ctx.request_repaint();
        }
    }

    fn lane_rects(&self) -> impl Iterator<Item = Rect> {
        let rect = self.response.rect;
        self.lanes.iter().scan(self.above.bottom(), move |y, lane| {
            let row = Rect::from_x_y_ranges(rect.x_range(), *y..=*y + lane.height());
            *y = row.bottom();
            Some(row)
        })
    }

    /// Draws the lanes, `value` saying what each step is in each, and takes what the pointer does to
    /// them.
    pub fn lanes(&self, value: impl Fn(usize, usize) -> i32) -> Vec<Edit> {
        let color = theme::accent();
        let hover = self.response.hover_pos().filter(|p| p.x >= self.above.left());
        for (l, (lane, row)) in self.lanes.iter().zip(self.lane_rects()).enumerate() {
            if l % 2 == 1 {
                self.painter.rect_filled(row, 0.0, Color32::from_black_alpha(40));
            }
            self.painter.text(pos2(row.left() + 4.0, row.center().y), Align2::LEFT_CENTER, lane.name, FontId::proportional(9.5), theme::text_dim());
            for step in 0..self.count {
                let (a, b) = self.span(step);
                let v = value(l, step);
                match lane.shows {
                    Shows::Dot if v != 0 => _ = self.painter.circle_filled(pos2((a + b) / 2.0, row.center().y), 4.0, color),
                    Shows::Dot => _ = self.painter.circle_stroke(pos2((a + b) / 2.0, row.center().y), 3.5, Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.5))),
                    Shows::Block { color, levels, .. } => {
                        let level = levels.get(v.max(0) as usize).copied().unwrap_or(0.0);
                        if level > 0.0 {
                            let cell = Rect::from_min_max(pos2(a + 1.0, row.top() + 2.0), pos2(b - 1.0, row.bottom() - 2.0));
                            self.painter.rect_filled(cell, 2.0, color.gamma_multiply(0.35 + 0.65 * level));
                        }
                    }
                    Shows::Bar { low, high, from, rest, text, .. } => {
                        let y = |v: i32| egui::remap(v as f32, low as f32..=high as f32, row.bottom() - 2.0..=row.top() + 2.0);
                        let (top, bottom) = (y(v.max(from)), y(v.min(from)));
                        let bar = Rect::from_min_max(pos2(a + 1.0, top), pos2(b - 1.0, bottom.max(top + 1.5)));
                        self.painter.rect_filled(bar, 1.0, color.gamma_multiply(if v == rest { 0.3 } else { 0.6 }));
                        let pointed = hover.is_some_and(|p| row.contains(p) && self.steps.at(p.x) == step);
                        if v != rest || pointed {
                            // At the foot of the bar, or across from it where bars go both ways.
                            let beside = if from > low && v >= from { 7.0 } else { -6.0 };
                            self.painter.text(pos2((a + b) / 2.0, y(from) + beside), Align2::CENTER_CENTER, text(v), FontId::proportional(9.0), theme::text());
                        }
                    }
                }
            }
        }
        self.edits(value)
    }

    fn edits(&self, value: impl Fn(usize, usize) -> i32) -> Vec<Edit> {
        let Some(pos) = self.response.interact_pointer_pos() else { return Vec::new() };
        // A drag stays in the lane it began in.
        let (from, moved) = self.ctx.input(|i| (i.pointer.press_origin().unwrap_or(pos), i.pointer.delta().x));
        let Some((l, row)) = self.lane_rects().enumerate().find(|(_, r)| r.contains(from)).filter(|_| from.x >= self.above.left()) else { return Vec::new() };
        let step = self.steps.at(pos.x);
        let set = |value: i32| vec![Edit { lane: l, step, value }];
        match self.lanes[l].shows {
            Shows::Dot if self.response.clicked() => set((value(l, step) == 0) as i32),
            Shows::Block { next, .. } if self.response.clicked() => set(next.get(value(l, step).max(0) as usize).copied().unwrap_or(0)),
            Shows::Bar { rest, .. } if self.response.double_clicked() => set(rest),
            Shows::Bar { low, high, every, .. } if self.response.dragged() || self.response.clicked() => {
                let v = egui::remap_clamp(pos.y, row.bottom() - 2.0..=row.top() + 2.0, low as f32..=high as f32);
                let v = ((v / every as f32).round() as i32 * every).clamp(low, high);
                // Every step gone over since the last frame, not only the one it is over now.
                let before = if self.response.drag_started() { step } else { self.steps.at(pos.x - moved) };
                (before.min(step)..=before.max(step)).map(|step| Edit { lane: l, step, value: v }).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The names' column beside the picture.
    pub fn beside(&self) -> Rect {
        Rect::from_min_size(pos2(self.response.rect.left(), self.above.top()), vec2(NAMES_W, self.above.height()))
    }
}
