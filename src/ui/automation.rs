//! Automation lanes: the editor for one lane's points, which modulators' cycles, the Time device's map
//! and the Ducker's curve use too (see `Span`), and the
//! Automation view of a track's lanes.

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui,
    pos2, vec2,
};

use super::arranger::Arranger;
use super::axis::{self, TimeAxis};
use super::{theme, widgets};
use crate::model::{AutomationPoint, AutomationShape, DEFAULT_HANDLES, Param, ParamTarget, Project, insert_point, sort_points};
use crate::model::automation_segment as segment;
use crate::multiplayer::On;
use crate::session::{Focus, Session, Snap};
use crate::keymap::{self, Action};

/// Room above and below a lane's values.
pub const PAD: f32 = 4.0;
const HIT: f32 = 6.0;

/// Values spread evenly over a lane's height.
pub const EVEN: [[f32; 2]; 2] = [[0.0, 0.0], [1.0, 1.0]];

/// Where a lane's values go: its rect, and how far up it each value is (see `Lane::places`).
#[derive(Clone, Copy)]
struct Area<'a> {
    rect: Rect,
    places: &'a [[f32; 2]],
}

/// What `places` have at `x`, going from their column `from` to the other, straight between two.
fn placed(places: &[[f32; 2]], x: f32, from: usize) -> f32 {
    let i = places.partition_point(|p| p[from] < x).clamp(1, places.len() - 1);
    let (a, b) = (places[i - 1], places[i]);
    a[1 - from] + (x - a[from]) / (b[from] - a[from]) * (b[1 - from] - a[1 - from])
}

impl Area<'_> {
    fn y(&self, value: f32) -> f32 {
        self.rect.bottom() - PAD - placed(self.places, value, 0) * (self.rect.height() - PAD * 2.0)
    }

    fn value(&self, y: f32) -> f32 {
        let k = ((self.rect.bottom() - PAD - y) / (self.rect.height() - PAD * 2.0)).clamp(0.0, 1.0);
        placed(self.places, k, 1)
    }
}

fn point_pos(area: &Area, axis: &TimeAxis, p: &AutomationPoint) -> Pos2 {
    pos2(axis.x_written(p.beat), area.y(p.value))
}

fn hit(area: &Area, axis: &TimeAxis, points: &[AutomationPoint], pos: Pos2) -> Option<usize> {
    points
        .iter()
        .enumerate()
        .map(|(i, p)| (i, point_pos(area, axis, p).distance(pos)))
        .filter(|(_, d)| *d <= HIT)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Where a Bezier segment's handle sits, as (beat, value): `which` 0 hangs off the previous point,
/// 1 off this one.
fn handle_at(points: &[AutomationPoint], index: usize, which: usize) -> (f64, f32) {
    let (a, b) = (points[index - 1], points[index]);
    let [t, dv] = b.handles[which];
    let anchor = if which == 0 { a.value } else { b.value };
    (a.beat + t as f64 * (b.beat - a.beat), (anchor + dv).clamp(0.0, 1.0))
}

fn handle_pos(area: &Area, axis: &TimeAxis, points: &[AutomationPoint], index: usize, which: usize) -> Pos2 {
    let (beat, value) = handle_at(points, index, which);
    pos2(axis.x_written(beat), area.y(value))
}

fn bezier_segments(points: &[AutomationPoint]) -> impl Iterator<Item = usize> + '_ {
    (1..points.len()).filter(|i| points[*i].shape == AutomationShape::Bezier)
}

/// Every Bezier handle of a lane's points, as (beat, value).
pub fn handles(points: &[AutomationPoint]) -> impl Iterator<Item = (f64, f32)> + '_ {
    bezier_segments(points).flat_map(move |i| [handle_at(points, i, 0), handle_at(points, i, 1)])
}

fn hit_handle(area: &Area, axis: &TimeAxis, points: &[AutomationPoint], pos: Pos2) -> Option<(usize, usize)> {
    bezier_segments(points)
        .flat_map(|i| [(i, 0), (i, 1)])
        .map(|(i, w)| ((i, w), handle_pos(area, axis, points, i, w).distance(pos)))
        .filter(|(_, d)| *d <= HIT)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(h, _)| h)
}

#[derive(Clone, Copy)]
enum LaneDrag {
    /// A point, and where it was left: what owns the points may put others in around it between
    /// frames (a note's curve read back through a slice gains points at the slice's ends), so it is
    /// found again by that.
    Point { index: usize, at: (f64, f32) },
    Handle { index: usize, which: usize },
    Tension { index: usize, start: f32, origin_y: f32, sign: f32 },
}

fn segment_at(points: &[AutomationPoint], beat: f64) -> Option<usize> {
    let i = points.partition_point(|p| p.beat <= beat);
    (i > 0 && i < points.len()).then_some(i)
}

fn sample(area: &Area, axis: &TimeAxis, points: &[AutomationPoint], index: usize, out: &mut Vec<Pos2>) {
    let (a, b) = (points[index - 1], points[index]);
    let (xa, xb) = (axis.x_written(a.beat), axis.x_written(b.beat));
    let from = xa.max(area.rect.left() - 2.0);
    let to = xb.min(area.rect.right() + 2.0);
    if to < from {
        return;
    }
    out.push(pos2(from, area.y(segment(a.value, &b, ((axis.written(from) - a.beat) / (b.beat - a.beat).max(1e-9)).max(0.0)))));
    let step = if b.shape == AutomationShape::Curve && b.tension == 0.0 && area.places.len() == 2 { to - from } else { 1.0 };
    let mut x = from + step;
    while x < to {
        let t = (axis.written(x) - a.beat) / (b.beat - a.beat).max(1e-9);
        out.push(pos2(x, area.y(segment(a.value, &b, t))));
        x += step;
    }
    if b.shape == AutomationShape::Hold {
        out.push(pos2(to, area.y(a.value)));
    }
    out.push(pos2(to, area.y(if xb <= area.rect.right() + 2.0 { b.value } else { segment(a.value, &b, (axis.written(to) - a.beat) / (b.beat - a.beat).max(1e-9)) })));
}

/// How a lane of points is laid out and edited, past what automation needs.
pub struct Lane<'a> {
    /// How far up its height values are, both 0 to 1 and rising, straight between two of them:
    /// `EVEN`, or uneven where it lies over rows that are.
    pub places: &'a [[f32; 2]],
    /// The bars its background and grid are painted with under the line, the axis's swing moving
    /// the grid as it moves the points; without, the lane draws over what is there.
    pub bars: Option<&'a crate::model::Bars>,
    /// The step values move in unless snapping is bypassed, if they move in steps.
    pub step: Option<f32>,
    /// Where points can go.
    pub beats: (f64, f64),
    /// Whether the area under the line is filled.
    pub fill: bool,
    /// Whether a click or drag where no point is adds one; without, only the points there move.
    pub adds: bool,
}

/// A shape edited across `rect` from end to end: a modulator's cycle, the Time device's map, a Ducker's
/// curve. Its start and end are the cell's own edges.
pub struct Span {
    rect: Rect,
    length: f64,
    pub axis: TimeAxis,
    pub snap: Snap,
}

impl Span {
    /// Over `length` beats, on the user's `grid` but no coarser than `finest` of them, so a short one still
    /// takes a shape, moved by `swing` where it is written on the song's.
    pub fn new(rect: Rect, length: f64, finest: f64, grid: crate::session::Grid, swing: Option<&crate::model::Swing>) -> Self {
        let mut axis = TimeAxis::at(rect.left(), 0.0, (rect.width() / length as f32).max(1e-3));
        if let Some(swing) = swing {
            axis.swing(swing.clone());
        }
        let snap = match grid.snap(axis.px_per_beat) {
            Snap::Off => Snap::Off,
            Snap::Grid(grid) => Snap::Grid(grid.min(finest)),
        };
        Self { rect, length, axis, snap }
    }

    /// Edits `points` in it as `edit_points` does, over what `painter` drew; none leaves its ends.
    #[allow(clippy::too_many_arguments)]
    pub fn edit(&self, ui: &mut Ui, painter: &egui::Painter, id: egui::Id, points: &mut Vec<AutomationPoint>, param: &Param, color: Color32, bars: Option<&crate::model::Bars>, step: Option<f32>) -> Response {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(self.rect));
        child.set_clip_rect(self.rect.intersect(painter.clip_rect()));
        let lane = Lane { places: &EVEN, bars, step, beats: (0.0, self.length), fill: true, adds: true };
        edit_points(&mut child, self.rect, id, points, param, &self.axis, self.snap, color, &lane, true)
    }

    /// Where `value` is at `beat`.
    pub fn at(&self, beat: f64, value: f32) -> Pos2 {
        pos2(self.axis.x_written(beat), Area { rect: self.rect, places: &EVEN }.y(value))
    }

    /// Marks where it is played now.
    pub fn mark(&self, painter: &egui::Painter, beat: f64, value: f32) {
        painter.vline(self.axis.x_written(beat), self.rect.y_range(), Stroke::new(1.0_f32, theme::playhead()));
        painter.circle_filled(self.at(beat, value), 3.0, theme::playhead());
    }
}

#[allow(clippy::too_many_arguments)]
pub fn lane_editor(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    points: &mut Vec<AutomationPoint>,
    param: &Param,
    axis: &TimeAxis,
    snap: Snap,
    color: Color32,
    bars: &crate::model::Bars,
    editable: bool,
    adds: bool,
) -> Response {
    let lane = Lane { places: &EVEN, bars: Some(bars), step: None, beats: (0.0, f64::MAX), fill: true, adds };
    edit_points(ui, rect, id, points, param, axis, snap, color, &lane, editable)
}

/// A lane editing `points`: click or drag to add and move them, alt-click to delete, alt-drag a
/// segment to bend it, right-click for a point's shape. Shared by automation, modulators' cycles and
/// notes' expression.
#[allow(clippy::too_many_arguments)]
pub fn edit_points(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    points: &mut Vec<AutomationPoint>,
    param: &Param,
    axis: &TimeAxis,
    snap: Snap,
    color: Color32,
    lane: &Lane,
    editable: bool,
) -> Response {
    let area = &Area { rect, places: lane.places };
    let mut response = ui.interact(rect, id, if editable { Sense::click_and_drag() } else { Sense::click() });
    super::widgets::name_area(&response, &format!("{} curve", param.name));
    // Drawn over something else, points at its ends show whole.
    let painter = match lane.bars {
        Some(_) => ui.painter_at(rect),
        None => ui.painter().with_clip_rect(rect.expand2(vec2(HIT, 0.0)).intersect(ui.clip_rect())),
    };
    let alt = keymap::active(ui, Action::Tension);
    let bypass = keymap::active(ui, Action::SnapBypass);
    let (first_beat, last_beat) = lane.beats;
    let beat_at = |x: f32| snap.apply(axis.written(x), bypass).clamp(first_beat, last_beat);
    let value_at = |y: f32| match lane.step {
        Some(step) if !bypass => ((area.value(y) / step).round() * step).clamp(0.0, 1.0),
        _ => area.value(y),
    };
    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    let drag_key = id.with("drag");
    let menu_key = id.with("menu");

    if editable
        && response.drag_started_by(egui::PointerButton::Primary)
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let handle = hit_handle(area, axis, points, origin);
        let drag = match (hit(area, axis, points, origin), segment_at(points, axis.written(origin.x))) {
            (Some(i), _) => Some(LaneDrag::Point { index: i, at: (points[i].beat, points[i].value) }),
            (None, _) if let Some((index, which)) = handle => Some(LaneDrag::Handle { index, which }),
            // Bezier segments bend with their handles, not with tension.
            (None, Some(index)) if alt && points[index].shape == AutomationShape::Bezier => None,
            (None, Some(index)) if alt => {
                let (a, b) = (points[index - 1].value, points[index].value);
                Some(LaneDrag::Tension { index, start: points[index].tension, origin_y: origin.y, sign: if b < a { -1.0 } else { 1.0 } })
            }
            _ if lane.adds => {
                let point = AutomationPoint::new(beat_at(origin.x), value_at(origin.y));
                Some(LaneDrag::Point { index: insert_point(points, point), at: (point.beat, point.value) })
            }
            _ => None,
        };
        if let Some(drag) = drag {
            ui.data_mut(|d| d.insert_temp(drag_key, drag));
            response.mark_changed();
        }
    }

    let drag = ui.data(|d| d.get_temp::<LaneDrag>(drag_key));
    if response.dragged_by(egui::PointerButton::Primary)
        && let Some(pos) = pointer
    {
        match drag {
            Some(LaneDrag::Point { index, at }) if !points.is_empty() => {
                let left = |p: &AutomationPoint| (p.beat - at.0).abs() < 1e-6 && (p.value - at.1).abs() < 1e-5;
                let index = if points.get(index).is_some_and(left) { index } else { points.iter().position(left).unwrap_or(index.min(points.len() - 1)) };
                let lo = if index > 0 { points[index - 1].beat } else { first_beat };
                let hi = points.get(index + 1).map_or(last_beat, |p| p.beat);
                let beat = beat_at(pos.x).clamp(lo, hi);
                let value = value_at(pos.y);
                let point = &mut points[index];
                if point.beat != beat || point.value != value {
                    point.beat = beat;
                    point.value = value;
                    response.mark_changed();
                }
                ui.data_mut(|d| d.insert_temp(drag_key, LaneDrag::Point { index, at: (beat, value) }));
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            }
            Some(LaneDrag::Handle { index, which }) if index > 0 && index < points.len() => {
                let (a, b) = (points[index - 1], points[index]);
                let t = ((axis.written(pos.x) - a.beat) / (b.beat - a.beat).max(1e-9)).clamp(0.0, 1.0) as f32;
                let anchor = if which == 0 { a.value } else { b.value };
                let handle = [t, area.value(pos.y) - anchor];
                if points[index].handles[which] != handle {
                    points[index].handles[which] = handle;
                    response.mark_changed();
                }
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            }
            Some(LaneDrag::Tension { index, start, origin_y, sign }) if index < points.len() => {
                let point = &mut points[index];
                let dy = pos.y - origin_y;
                let tension = if point.shape.periodic() { start - dy / 150.0 } else { start + dy / 100.0 * sign };
                let tension = tension.clamp(-1.0, 1.0);
                if point.tension != tension {
                    point.tension = tension;
                    response.mark_changed();
                }
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
            }
            _ => {}
        }
    }

    if response.drag_stopped() {
        ui.data_mut(|d| d.remove::<LaneDrag>(drag_key));
        sort_points(points);
    }

    if editable
        && response.clicked()
        && let Some(pos) = pointer
    {
        match hit(area, axis, points, pos) {
            Some(i) if alt => {
                points.remove(i);
            }
            Some(_) => {}
            None if hit_handle(area, axis, points, pos).is_some() || !lane.adds => {}
            None => {
                insert_point(points, AutomationPoint::new(beat_at(pos.x), value_at(pos.y)));
            }
        }
        response.mark_changed();
    }

    if editable && response.secondary_clicked() {
        let index = pointer.and_then(|p| hit(area, axis, points, p));
        ui.data_mut(|d| match index {
            Some(i) => d.insert_temp(menu_key, i),
            None => d.remove::<usize>(menu_key),
        });
    }
    let mut changed = false;
    if let Some(index) = ui.data(|d| d.get_temp::<usize>(menu_key)).filter(|i| *i < points.len()) {
        egui::Popup::context_menu(&response).show(|ui| {
            if index > 0 {
                crate::ui::widgets::menu_heading(ui, "From previous point");
                for shape in AutomationShape::ALL {
                    if crate::ui::widgets::menu_choice(ui, points[index].shape == shape, shape.label()).clicked() {
                        points[index].shape = shape;
                        changed = true;
                        ui.close();
                    }
                }
                let point = points[index];
                let shaped = if point.shape == AutomationShape::Bezier { point.handles != DEFAULT_HANDLES } else { point.tension != 0.0 };
                if shaped && crate::ui::widgets::menu_item(ui, "Reset Curve").clicked() {
                    points[index].tension = 0.0;
                    points[index].handles = DEFAULT_HANDLES;
                    changed = true;
                    ui.close();
                }
            }
            if crate::ui::widgets::menu_item(ui, "Delete Point").clicked() {
                points.remove(index);
                changed = true;
                ui.close();
            }
        });
    }
    if changed {
        response.mark_changed();
    }

    if let Some(bars) = lane.bars {
        painter.rect_filled(rect, 0.0, theme::lane());
        super::axis::draw_grid(&painter, rect, axis, bars, snap);
        let mid = area.y(param.default);
        painter.line_segment([pos2(rect.left(), mid), pos2(rect.right(), mid)], Stroke::new(1.0_f32, theme::grid_sub()));
    }

    let line_color = color.gamma_multiply(0.9);
    if points.is_empty() {
        let y = area.y(param.value);
        painter.line_segment(
            [pos2(rect.left(), y), pos2(rect.right(), y)],
            Stroke::new(1.0_f32, theme::text_dim()),
        );
    } else {
        let active = match drag {
            Some(LaneDrag::Tension { index, .. }) => Some(index),
            _ if alt => pointer.filter(|p| hit(area, axis, points, *p).is_none()).and_then(|p| segment_at(points, axis.written(p.x))).filter(|i| points[*i].shape != AutomationShape::Bezier),
            _ => None,
        };
        let mut pts: Vec<Pos2> = Vec::with_capacity(rect.width() as usize + points.len() * 2);
        let first = point_pos(area, axis, &points[0]);
        pts.push(pos2(rect.left().min(first.x), first.y));
        pts.push(first);
        for index in 1..points.len() {
            sample(area, axis, points, index, &mut pts);
        }
        let last = point_pos(area, axis, points.last().unwrap());
        pts.push(last);
        pts.push(pos2(rect.right().max(last.x), last.y));

        // The fill under the line is one mesh rather than a polygon per pixel.
        let fill = color.gamma_multiply(0.15);
        let mut mesh = egui::Mesh::default();
        for pair in pts.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if b.x <= a.x || !lane.fill {
                continue;
            }
            let base = mesh.vertices.len() as u32;
            for p in [a, b, pos2(b.x, rect.bottom()), pos2(a.x, rect.bottom())] {
                mesh.colored_vertex(p, fill);
            }
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base, base + 2, base + 3);
        }
        painter.add(Shape::mesh(mesh));
        painter.add(Shape::line(pts, Stroke::new(1.5_f32, line_color)));
        if let Some(index) = active {
            let mut seg = Vec::new();
            sample(area, axis, points, index, &mut seg);
            painter.add(Shape::line(seg, Stroke::new(2.0_f32, theme::text())));
            ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
            let p = points[index];
            if p.shape.periodic()
                && let Some(pos) = pointer
            {
                let text = format!("{} × {}", p.cycles(), p.shape.label());
                painter.text(pos + egui::vec2(10.0, -6.0), Align2::LEFT_BOTTOM, text, FontId::proportional(10.5), theme::text());
            }
        }

        let hot_handle = match drag {
            Some(LaneDrag::Handle { index, which }) => Some((index, which)),
            _ => pointer.filter(|p| hit(area, axis, points, *p).is_none()).and_then(|p| hit_handle(area, axis, points, p)),
        };
        if editable {
            for index in bezier_segments(points) {
                for which in 0..2 {
                    let anchor = point_pos(area, axis, &points[index - 1 + which]);
                    let at = handle_pos(area, axis, points, index, which);
                    let hot = hot_handle == Some((index, which));
                    painter.line_segment([anchor, at], Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.6)));
                    let size = if hot { 4.5 } else { 3.0 };
                    painter.rect_filled(Rect::from_center_size(at, egui::vec2(size, size) * 2.0), 1.0, if hot { theme::text() } else { line_color });
                }
            }
        }
        if hot_handle.is_some() && !response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }

        let hovered = pointer.and_then(|p| hit(area, axis, points, p));
        for (i, p) in points.iter().enumerate() {
            let pos = point_pos(area, axis, p);
            if hovered == Some(i) {
                painter.circle_filled(pos, 5.0, theme::text());
                painter.text(
                    pos + egui::vec2(8.0, -8.0),
                    Align2::LEFT_BOTTOM,
                    param.format(p.value),
                    FontId::proportional(10.5),
                    theme::text(),
                );
            } else {
                painter.circle_filled(pos, 3.5, line_color);
            }
        }
        if hovered.is_some() && !response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
    }

    response
}

/// The width of the Automation view's list of lanes.
const LIST_W: f32 = 210.0;

/// The Automation view: the selected track's lanes in a list, and the chosen one under a ruler.
pub fn view(ui: &mut Ui, project: &mut Project, session: &mut Session, arranger: &mut Arranger) {
    let Some(track_id) = session.selection.track else {
        widgets::empty_panel(ui, "Select a track to edit its automation");
        return;
    };
    let time = axis::SongTime::of(project);
    let snap = session.grid.snap(arranger.axis.px_per_beat);
    let Some(track) = project.track_mut(track_id) else { return };

    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let list = Rect::from_min_max(full.min, pos2(full.left() + LIST_W, full.bottom()));
    let ruler = Rect::from_min_max(pos2(list.right(), full.top()), pos2(full.right(), full.top() + 20.0));
    let editor = Rect::from_min_max(pos2(list.right(), ruler.bottom()), full.max);

    let selected_lane = match session.selection.lane {
        Some((t, l)) if t == track_id && l < track.automation.len() => Some(l),
        _ => None,
    };
    let shown = selected_lane.or(if track.automation.is_empty() { None } else { Some(0) });
    let mut select = None;
    let mut add = None;
    widgets::table_in(ui, "lanes", list, |table| {
        table.title_with("Lanes", &track.automation.len().to_string(), |ui| {
            let response = widgets::segment(ui, false, "+ Lane").on_hover_text("Automate another parameter");
            egui::Popup::menu(&response).id(response.id.with("lanes")).show(|ui| {
                widgets::long_list(ui, |ui| {
                    let mut targets = vec![ParamTarget::Volume, ParamTarget::Pan];
                    targets.extend(track.sends.iter().map(|s| ParamTarget::Send(s.to)));
                    for d in &track.devices {
                        for p in 0..d.params.len() {
                            targets.push(ParamTarget::Device { device: d.id, param: p });
                        }
                    }
                    for target in targets {
                        if track.lane_index(target).is_none() && track.automatable(target) && widgets::menu_item(ui, track.param_label(target)).clicked() {
                            add = Some(target);
                            ui.close();
                        }
                    }
                });
            });
        });
        widgets::List::new("lanes").show(table, |table| {
            for (i, lane) in track.automation.iter().enumerate() {
                let response = widgets::ListRow::new(&track.param_label(lane.target)).selected(shown == Some(i)).detail(format!("{} pts", lane.points.len())).show(table);
                if response.clicked() {
                    select = Some(i);
                }
            }
        });
    });
    if let Some(target) = add {
        let lane = track.ensure_lane(target);
        track.automation_open = true;
        session.open_lane(track_id, lane, None);
    } else if let Some(i) = select {
        session.open_lane(track_id, i, None);
    }
    let selected_lane = select.or(shown);

    let mut view = arranger.axis.clone();
    view.left = editor.left();
    if let Some(beat) = session.people.sought().and_then(|s| s.beat()) {
        view.reveal(ruler, beat);
    }
    let mut dummy = 0.0;
    axis::wheel(ui, Rect::from_min_max(ruler.min, editor.max), &mut view, &mut dummy);
    arranger.axis.scroll = view.scroll;
    arranger.axis.px_per_beat = view.px_per_beat;

    let painter = ui.painter_at(ruler);
    axis::draw_ruler(&painter, ruler, &view, &time.bars, None, false);
    session.people.place_in_time(ui, On::Ruler, ruler, ruler, &view);

    match selected_lane {
        Some(index) => {
            session.people.place_in_time(ui, On::Lane(track_id, index), editor, editor, &view);
            let target = track.automation[index].target;
            let Some(param) = track.param(target).cloned() else { return };
            let color = track.color;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(editor));
            child.set_clip_rect(editor);
            let response = lane_editor(&mut child, editor, ui.id().with(("automation_lane", track_id, index)), &mut track.automation[index].points, &param, &view, snap, color, &time.bars, session.tool != crate::session::Tool::Time, true);
            if response.is_pointer_button_down_on() {
                session.focus = Focus::Editor;
            }
            axis::click_locate(ui, &response, &view, session);
            let painter = ui.painter_at(editor);
            painter.text(
                editor.left_top() + egui::vec2(8.0, 6.0),
                egui::Align2::LEFT_TOP,
                track.param_label(target),
                egui::FontId::proportional(10.5),
                theme::text_dim(),
            );
            axis::draw_playhead(&painter, editor, &view, session.transport.playhead);
        }
        None => {
            widgets::placeholder(&ui.painter_at(editor), editor, "No automation lanes. Add one, or right-click a knob.");
        }
    }
    ui.painter().line_segment([list.right_top(), list.right_bottom()], Stroke::new(1.0_f32, theme::separator()));
}

