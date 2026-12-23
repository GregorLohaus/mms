//! Moving by hand, with handles over the picture, what a device puts somewhere in it: a Mask's
//! shape and its points, a Transform's picture. In the Preview, and in the Mask's editor.

use eframe::egui::{self, Color32, Pos2, Rect, Response, Shape, Stroke, Vec2, pos2, vec2};

use super::theme;
use super::widgets::{self, Handle};
use crate::compositor::look::{self, Placing};
use crate::compositor::mask::{Mask, Shape as Kind};
use crate::compositor::Plane;
use crate::model::{ParamTarget, Track, Uid, mask};

/// The lines of the picture everything of a Mask is measured in here: those its pixels are of.
const LINES: f32 = 1080.0;
/// How far from the shape its rotation's handle is, and its feathers' from its edge, on screen.
const TURN_AWAY: f32 = 26.0;
const FEATHER_AWAY: f32 = 14.0;
/// How near the line of a path is double-clicked to give it a point.
const LINE_REACH: f32 = 8.0;

/// The picture a device is moved over: where its canvas is on screen, how the device lies on that,
/// and when.
pub struct Over {
    pub canvas: Rect,
    pub placing: Placing,
    pub beat: f64,
    /// While the song plays, what is automated goes by its automation, not by hand.
    pub playing: bool,
}

/// What a handle moves.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Middle,
    Turn,
    /// Its scale, by a corner.
    Size(usize),
    Width(usize),
    Height(usize),
    Corner,
    FeatherIn,
    FeatherOut,
    Point(usize),
}

/// What is dragged: where it was taken hold of, and every parameter as it was then.
#[derive(Clone)]
struct Grab {
    from: Pos2,
    values: Vec<f32>,
}

fn chosen_id(device: Uid) -> egui::Id {
    egui::Id::new(("mask_point", device))
}

/// The point of a Mask's path taken hold of last.
pub fn chosen_point(ctx: &egui::Context, device: Uid) -> usize {
    ctx.data(|d| d.get_temp(chosen_id(device))).unwrap_or(0)
}

pub fn choose_point(ctx: &egui::Context, device: Uid, k: usize) {
    ctx.data_mut(|d| d.insert_temp(chosen_id(device), k));
}

/// Where places around a device's middle, in lines of its picture and before it is turned, are on
/// screen, and the other way.
struct Around<'a> {
    over: &'a Over,
    /// Its middle in the picture, 0..1 across and down.
    middle: [f32; 2],
    /// Clockwise, in radians.
    turn: f32,
}

impl Around<'_> {
    fn on_screen(&self, p: [f32; 2]) -> Option<Pos2> {
        let (s, c) = self.turn.sin_cos();
        let [x, y] = [p[0] * c - p[1] * s, p[0] * s + p[1] * c];
        let at = self.over.placing.turned.lies([self.middle[0] + x / (LINES * self.over.placing.aspect), self.middle[1] + y / LINES])?;
        Some(self.over.canvas.min + vec2(at[0], at[1]) * self.over.canvas.size())
    }

    /// Where `p` is around the middle, in lines, as the picture lies: not turned with the device.
    fn level(&self, p: Pos2) -> Option<Vec2> {
        let at = in_plane(self.over.canvas, &self.over.placing.turned, p)?;
        Some(vec2((at[0] - self.middle[0]) * LINES * self.over.placing.aspect, (at[1] - self.middle[1]) * LINES))
    }

    /// A step across the picture as the device sees it, turned with it.
    fn turned(&self, v: Vec2) -> Vec2 {
        let (s, c) = self.turn.sin_cos();
        vec2(v.x * c + v.y * s, v.y * c - v.x * s)
    }
}

fn in_plane(canvas: Rect, plane: &Plane, p: Pos2) -> Option<[f32; 2]> {
    let share = (p - canvas.min) / canvas.size();
    plane.at([share.x, share.y])
}

/// A line over a picture, seen on dark and on bright ones.
fn stroke(painter: &egui::Painter, points: &[Option<Pos2>], width: f32, color: Color32) {
    for piece in points.split(|p| p.is_none()) {
        let line: Vec<Pos2> = piece.iter().flatten().copied().collect();
        if line.len() > 1 {
            painter.add(Shape::line(line.clone(), Stroke::new(width + 2.0, Color32::from_black_alpha(110))));
            painter.add(Shape::line(line, Stroke::new(width, color)));
        }
    }
}

/// The middle of the side of a path from its point `after` on, and which way is out of it there.
fn side(path: &[([f32; 2], usize)], after: usize) -> Option<([f32; 2], [f32; 2])> {
    let next = |i: usize| path[(i + 1) % path.len()].0;
    let area: f32 = (0..path.len()).map(|i| path[i].0[0] * next(i)[1] - next(i)[0] * path[i].0[1]).sum();
    let legs: Vec<usize> = (0..path.len()).filter(|i| path[*i].1 == after).collect();
    let i = *legs.get(legs.len() / 2)?;
    let (a, b) = (path[i].0, next(i));
    let along = [b[0] - a[0], b[1] - a[1]];
    let length = along[0].hypot(along[1]).max(1e-6) * if area < 0.0 { -1.0 } else { 1.0 };
    // An even count of legs meets in the side's middle, an odd one has it halfway along one.
    let at = if legs.len().is_multiple_of(2) { a } else { [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5] };
    Some((at, [along[1] / length, -along[0] / length]))
}

/// Draws `device`'s handles over the picture and moves it by them, on `graph`, which takes clicks and
/// drags. Gives what was done, by the name the history has for it.
pub fn handles(painter: &egui::Painter, graph: &Response, track: &mut Track, device: Uid, over: &Over) -> Option<String> {
    let d = track.devices.iter().find(|d| d.id == device)?;
    let name = d.name.clone();
    let mask = if d.is_mask() { Some(look::mask_of(track, d, over.beat)?) } else { None };
    let named = |name: &str| d.params.iter().position(|p| p.name == name);
    let (x, y, scale, turn) = (named("X")?, named("Y")?, named("Scale")?, named("Rotation")?);
    let values: Vec<f32> = (0..d.params.len()).map(|p| track.device_value(device, p, over.beat)).collect();
    // A Transform's picture is turned around the middle of the plane it is turned in.
    let middle = if mask.is_some() { [values[x] / 200.0 + 0.5, 0.5 - values[y] / 200.0] } else { [0.5, 0.5] };
    let around = Around { over, middle, turn: values[turn].to_radians() };
    let at = around.on_screen([0.0, 0.0])?;
    // How many points on screen a line is, about.
    let line = around.on_screen([0.0, 1.0]).map_or(0.0, |p| p.distance(at)).max(1e-4);
    let color = theme::accent();

    let parts = Parts::of(mask.as_ref(), &around, line);
    stroke(painter, &parts.outline, 1.5, color);
    for faint in &parts.faint {
        stroke(painter, faint, 1.0, color.gamma_multiply(0.6));
    }
    let area: Vec<Pos2> = parts.area.iter().flatten().copied().collect();
    let names: Vec<String> = parts.points.iter().enumerate().map(|(k, _)| format!("Point {}", k + 1)).collect();
    let chosen = chosen_point(painter.ctx(), device);
    let mut all: Vec<Handle<'_, Part>> = Vec::new();
    let mut add = |sets: Part, name: &'static str, at: Option<Pos2>, bends: bool| {
        if let Some(at) = at {
            let handle = Handle::new(sets, name, at, color);
            all.push(if bends { handle.bends() } else { handle });
        }
    };
    for (k, p) in parts.corners.iter().enumerate() {
        add(Part::Size(k), "Scale", *p, false);
    }
    for (k, p) in parts.sides.iter().enumerate() {
        let (part, name) = if k < 2 { (Part::Width(k), "Width") } else { (Part::Height(k - 2), "Height") };
        add(part, name, *p, false);
    }
    add(Part::Corner, "Corner", parts.corner, true);
    add(Part::FeatherIn, "Feather In", parts.feather[0], true);
    add(Part::FeatherOut, "Feather Out", parts.feather[1], true);
    if let Some((from, to)) = parts.turn {
        painter.line_segment([from, to], Stroke::new(1.0_f32, color));
        add(Part::Turn, "Rotation", Some(to), true);
    }
    // The points come first where they lie on others, and the inside of all of it last.
    let points = parts.points.iter().enumerate().filter_map(|(k, p)| Some(Handle::new(Part::Point(k), names[k].as_str(), (*p)?, if k == chosen { theme::select() } else { color })));
    let mut all: Vec<Handle<'_, Part>> = points.chain(all).collect();
    if matches!(mask, Some(Mask { shape: Kind::Line, .. })) {
        all.push(Handle::new(Part::Middle, "Position", at, color));
    }
    all.push(Handle::area(Part::Middle, "Position", &area));
    let held = widgets::handles(painter, graph, &all);
    if let Some(Part::Point(k)) = held.on.map(|h| h.sets).filter(|_| graph.drag_started() || graph.clicked()) {
        choose_point(painter.ctx(), device, k);
    }

    let grab_id = graph.id.with(("placing", device));
    let Some((part, to)) = held.dragged() else {
        painter.ctx().data_mut(|d| d.remove::<Grab>(grab_id));
        let on = held.on.map(|h| h.sets);
        return mask.as_ref().and_then(|m| edit_path(graph, track, device, m, &around, on));
    };
    let from = graph.ctx.input(|i| i.pointer.press_origin()).unwrap_or(to);
    let grab = painter.ctx().data_mut(|d| d.get_temp_mut_or_insert_with(grab_id, || Grab { from, values: values.clone() }).clone());
    let snaps = graph.ctx.input(|i| i.modifiers.shift);
    let was = |param: usize| grab.values[param];
    let (then, now) = (around.level(grab.from)?, around.level(to)?);
    let step = around.turned(now - then);
    let size = values[scale].max(1.0) / 100.0;
    let (wide, high) = (LINES * over.placing.aspect * 0.5, LINES * 0.5);
    let ends = |k: usize| if k == 0 { -1.0 } else { 1.0 };
    let (set, done) = match part {
        Part::Middle => {
            let (a, b) = (in_plane(over.canvas, &over.placing.moved, grab.from)?, in_plane(over.canvas, &over.placing.moved, to)?);
            (vec![(x, was(x) + (b[0] - a[0]) * 200.0), (y, was(y) - (b[1] - a[1]) * 200.0)], "Move")
        }
        Part::Turn => {
            let mut to = was(turn) + (now.angle() - then.angle()).to_degrees();
            if snaps {
                to = (to / 15.0).round() * 15.0;
            }
            (vec![(turn, (to + 180.0).rem_euclid(360.0) - 180.0)], "Rotate")
        }
        Part::Size(k) => {
            // As far as the corner goes from the middle, for one as far out as at its full size.
            let corner = around.level(parts.corners[k]?)?;
            let (out, full) = if values[scale] >= 1.0 { (corner.normalized(), corner.length() / size) } else { (then.normalized(), wide.hypot(high)) };
            (vec![(scale, (was(scale) + (now - then).dot(out) / full.max(1.0) * 100.0).max(0.0))], "Resize")
        }
        Part::Width(k) => (vec![(mask::WIDTH, was(mask::WIDTH) + ends(k) * step.x / (wide * size) * 100.0)], "Resize"),
        Part::Height(k) => (vec![(mask::HEIGHT, was(mask::HEIGHT) + ends(k) * step.y / (high * size) * 100.0)], "Resize"),
        Part::Corner => {
            let [w, h] = mask.as_ref()?.half(over.placing.aspect, LINES);
            (vec![(mask::CORNER, was(mask::CORNER) + (step.y - step.x) * 0.5 / w.min(h).max(1.0) * 100.0)], "Round")
        }
        Part::FeatherIn => (vec![(mask::FEATHER_IN, was(mask::FEATHER_IN) - step.dot(parts.out))], "Feather"),
        Part::FeatherOut => (vec![(mask::FEATHER_OUT, was(mask::FEATHER_OUT) + step.dot(parts.out))], "Feather"),
        Part::Point(k) => {
            let (px, py) = (mask::point(k, mask::POINT_X), mask::point(k, mask::POINT_Y));
            (vec![(px, was(px) + step.x / (wide * size) * 100.0), (py, was(py) - step.y / (high * size) * 100.0)], "Move")
        }
    };
    for (param, value) in set {
        let target = ParamTarget::Device { device, param };
        if !(over.playing && track.automated_value(target, over.beat).is_some()) {
            track.place(target, value, over.beat);
        }
    }
    Some(if let Part::Point(_) = part { format!("{done} {name} Point") } else { format!("{done} {name}") })
}

/// Double-clicking a path gives it a point there, double-clicking a point makes it a corner or a
/// curve, and right-clicking one takes it out.
fn edit_path(graph: &Response, track: &mut Track, device: Uid, mask: &Mask, around: &Around<'_>, on: Option<Part>) -> Option<String> {
    let Kind::Path(points) = &mask.shape else { return None };
    let on = if let Some(Part::Point(k)) = on { Some(k) } else { None };
    if let Some(k) = on {
        if graph.secondary_clicked() && track.remove_mask_point(device, k) {
            return Some("Remove Mask Point".into());
        }
        if graph.double_clicked() {
            let curve = if points[k].curve < 0.5 { 100.0 } else { 0.0 };
            track.place(ParamTarget::Device { device, param: mask::point(k, mask::POINT_CURVE) }, curve, around.over.beat);
            return Some("Curve Mask Point".into());
        }
        return None;
    }
    let p = graph.interact_pointer_pos().filter(|_| graph.double_clicked())?;
    // The place on its line nearest to the pointer.
    let path = mask.path(around.over.placing.aspect, LINES);
    let mut nearest: Option<(f32, usize, Pos2)> = None;
    for (i, (from, after)) in path.iter().enumerate() {
        let (Some(a), Some(b)) = (around.on_screen(*from), around.on_screen(path[(i + 1) % path.len()].0)) else { continue };
        let along = b - a;
        let q = a + along * ((p - a).dot(along) / along.length_sq().max(1e-6)).clamp(0.0, 1.0);
        if nearest.is_none_or(|n| q.distance(p) < n.0) {
            nearest = Some((q.distance(p), *after, q));
        }
    }
    let (_, after, q) = nearest.filter(|n| n.0 <= LINE_REACH)?;
    let at = around.turned(around.level(q)?);
    let new = point_at(mask, points, around.over.placing.aspect, after, [at.x, at.y]);
    track.add_mask_point(device, after + 1, new).then(|| {
        choose_point(&graph.ctx, device, after + 1);
        "Add Mask Point".to_string()
    })
}

/// A new point of a path between its point `after` and the next, `at` around the mask's middle in
/// lines, as much of a curve as those are.
fn point_at(mask: &Mask, points: &[mask::Point], aspect: f32, after: usize, at: [f32; 2]) -> mask::Point {
    let half = LINES * 0.5 * mask.scale.max(0.01);
    let curve = (points[after].curve + points[(after + 1) % points.len()].curve) * 0.5;
    mask::Point { x: at[0] / (half * aspect), y: -at[1] / half, curve }
}

/// Gives a Mask's path a point halfway from its point `after` to the next. Says which it is.
pub fn add_point_after(track: &mut Track, device: Uid, after: usize, beat: f64, aspect: f32) -> Option<usize> {
    let d = track.devices.iter().find(|d| d.id == device)?;
    let mask = look::mask_of(track, d, beat)?;
    let Kind::Path(points) = &mask.shape else { return None };
    let (at, _) = side(&mask.path(aspect, LINES), after)?;
    let new = point_at(&mask, points, aspect, after, at);
    track.add_mask_point(device, after + 1, new).then_some(after + 1)
}

/// What of a device is drawn over its picture, on screen, each where it can be seen.
#[derive(Default)]
struct Parts {
    outline: Vec<Option<Pos2>>,
    /// How far its feathers reach.
    faint: Vec<Vec<Option<Pos2>>>,
    /// What moves all of it.
    area: Vec<Option<Pos2>>,
    corners: [Option<Pos2>; 4],
    /// Its left, right, top and bottom.
    sides: [Option<Pos2>; 4],
    corner: Option<Pos2>,
    /// In and out, and which way out is where they are, before the mask is turned.
    feather: [Option<Pos2>; 2],
    out: Vec2,
    /// The line its rotation's handle is at the end of.
    turn: Option<(Pos2, Pos2)>,
    points: Vec<Option<Pos2>>,
}

impl Parts {
    fn of(mask: Option<&Mask>, around: &Around<'_>, line: f32) -> Self {
        let aspect = around.over.placing.aspect;
        let screen = |p: [f32; 2]| around.on_screen(p);
        let mut parts = Self::default();
        let Some(mask) = mask else {
            if let Some(corners) = around.over.placing.corners {
                parts.corners = corners.map(|c| Some(around.over.canvas.min + vec2(c[0], c[1]) * around.over.canvas.size()));
                parts.outline = parts.corners.iter().chain(&parts.corners[..1]).copied().collect();
                parts.area = parts.corners.to_vec();
            }
            parts.turn = parts.above(around, parts.corners[0].zip(parts.corners[1]).map(|(a, b)| a.lerp(b, 0.5)));
            return parts;
        };
        let lines = |out: f32| mask.outline(aspect, LINES, out).into_iter().map(screen).collect::<Vec<_>>();
        parts.outline = lines(mask.expand);
        let [w, h] = mask.half(aspect, LINES);
        let mut bounds = Rect::from_min_max(pos2(-w, -h), pos2(w, h));
        let path = mask.path(aspect, LINES);
        let edge = match &mask.shape {
            // Halfway round a quarter of it.
            Kind::Ellipse => {
                let (s, c) = std::f32::consts::FRAC_PI_4.sin_cos();
                let out = vec2(h * c, w * s).normalized();
                Some(([w * c, h * s], [out.x, out.y]))
            }
            Kind::Rectangle(corner) => {
                // As far in from its corner as it is round, and never on it.
                let r = (corner * w.min(h)).max(FEATHER_AWAY / line).min(w.min(h));
                parts.corner = screen([w - r, r - h]);
                Some(([w * 0.5, h], [0.0, 1.0]))
            }
            Kind::Line => Some(([0.0, LINES * 0.15], [1.0, 0.0])),
            Kind::Path(points) => {
                bounds = Rect::from_points(&path.iter().map(|(p, _)| pos2(p[0], p[1])).collect::<Vec<_>>());
                // Clear of the points, which may be in the corners.
                bounds = bounds.expand(FEATHER_AWAY / line);
                parts.points = points.iter().map(|p| screen([p.x * w, -p.y * h])).collect();
                side(&path, 1)
            }
            Kind::Track(_) => None,
        };
        if let Some((at, out)) = edge {
            let away = |far: f32| screen([at[0] + out[0] * far, at[1] + out[1] * far]);
            let feather = [mask.expand - mask.feather[0], mask.expand + mask.feather[1]];
            parts.feather = [away(feather[0] - FEATHER_AWAY / line), away(feather[1] + FEATHER_AWAY / line)];
            parts.out = vec2(out[0], out[1]);
            parts.faint = (0..2).filter(|k| mask.feather[*k] > 0.0).map(|k| lines(feather[k])).collect();
        }
        if let Kind::Line = mask.shape {
            let reach = LINE_REACH / line;
            let far = LINES * (aspect + 1.0);
            parts.area = vec![screen([-reach, -far]), screen([reach, -far]), screen([reach, far]), screen([-reach, far])];
            parts.turn = screen([0.0, 0.0]).zip(screen([0.0, -LINES * 0.3]));
            return parts;
        }
        if matches!(mask.shape, Kind::Ellipse | Kind::Rectangle(_)) {
            parts.sides = [[-w, 0.0], [w, 0.0], [0.0, -h], [0.0, h]].map(screen);
        }
        let Rect { min, max } = bounds;
        parts.corners = [[min.x, min.y], [max.x, min.y], [max.x, max.y], [min.x, max.y]].map(screen);
        parts.area = if path.is_empty() { mask.outline(aspect, LINES, 0.0).into_iter().map(screen).collect() } else { path.iter().map(|(p, _)| screen(*p)).collect() };
        parts.turn = parts.above(around, screen([(min.x + max.x) * 0.5, min.y]));
        parts
    }

    /// A rotation's handle on from the middle past `top`.
    fn above(&self, around: &Around<'_>, top: Option<Pos2>) -> Option<(Pos2, Pos2)> {
        let (top, middle) = (top?, around.on_screen([0.0, 0.0])?);
        let up = top - middle;
        let (s, c) = around.turn.sin_cos();
        let up = if up.length() > 1.0 { up.normalized() } else { vec2(s, -c) };
        Some((top, top + up * TURN_AWAY))
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, Modifiers, PointerButton, RawInput, Sense};

    use super::*;
    use crate::compositor::Camera;
    use crate::model::{AutomationPoint, Device};

    const DEVICE: Uid = Uid(7);
    const CANVAS: Rect = Rect { min: pos2(40.0, 30.0), max: pos2(40.0 + 960.0, 30.0 + 540.0) };

    fn track(name: &str, set: &[(&str, f32)]) -> Track {
        let mut track = Track::new(Uid(1), "Video", Color32::WHITE);
        track.devices.push(Device::create(name, DEVICE).unwrap());
        for (name, value) in set {
            let p = track.devices[0].params.iter_mut().find(|p| p.name == *name).unwrap();
            p.value = p.normalize(*value);
        }
        track
    }

    fn get(track: &Track, name: &str) -> f32 {
        let d = track.devices.iter().find(|d| d.id == DEVICE).unwrap();
        track.device_value(DEVICE, d.params.iter().position(|p| p.name == name).unwrap(), 0.0)
    }

    /// A place on screen, across and down from the canvas's middle.
    fn at(x: f32, y: f32) -> Pos2 {
        CANVAS.center() + vec2(x, y)
    }

    /// What the pointer does in the window, a step a frame: the steps of the history it makes.
    fn point(track: &mut Track, aspect: f32, steps: &[Vec<Event>], playing: bool, modifiers: Modifiers) -> Vec<String> {
        let ctx = egui::Context::default();
        let mut done: Vec<String> = Vec::new();
        for (k, events) in std::iter::once(&Vec::new()).chain(steps).enumerate() {
            let input = RawInput { events: events.clone(), time: Some(k as f64 * 0.02), modifiers, ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                    let graph = ui.allocate_rect(Rect::from_min_size(Pos2::ZERO, vec2(1040.0, 600.0)), Sense::click_and_drag());
                    let placing = look::placing(track, DEVICE, 0.0, aspect, [960, 540]).unwrap();
                    let over = Over { canvas: CANVAS, placing, beat: 0.0, playing };
                    done.extend(handles(&ui.painter().clone(), &graph, track, DEVICE, &over));
                });
            });
        }
        done.dedup();
        done
    }

    fn press(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }
    }

    fn drag_with(track: &mut Track, aspect: f32, from: Pos2, to: Pos2, playing: bool, modifiers: Modifiers) -> Vec<String> {
        let button = PointerButton::Primary;
        let steps = [vec![Event::PointerMoved(from)], vec![press(from, button, true)], vec![Event::PointerMoved(from.lerp(to, 0.5))], vec![Event::PointerMoved(to)], vec![press(to, button, false)]];
        point(track, aspect, &steps, playing, modifiers)
    }

    fn drag(track: &mut Track, from: Pos2, to: Pos2) -> Vec<String> {
        drag_with(track, 16.0 / 9.0, from, to, false, Modifiers::NONE)
    }

    fn click(track: &mut Track, at: Pos2, button: PointerButton, times: usize) -> Vec<String> {
        let mut steps = vec![vec![Event::PointerMoved(at)]];
        for _ in 0..times {
            steps.extend([vec![press(at, button, true)], vec![press(at, button, false)]]);
        }
        point(track, 16.0 / 9.0, &steps, false, Modifiers::NONE)
    }

    fn near(got: f32, want: f32) {
        assert!((got - want).abs() < 0.2, "{got}, not {want}");
    }

    #[test]
    fn a_mask_goes_where_it_is_dragged() {
        // 60% of the picture: 576 by 324 on a canvas of 960 by 540.
        let mut t = track("Mask", &[("Shape", mask::RECTANGLE as f32)]);
        assert_eq!(drag(&mut t, at(100.0, 50.0), at(196.0, -4.0)), ["Move Mask"]);
        near(get(&t, "X"), 20.0);
        near(get(&t, "Y"), 20.0);
        // The side it now has on the right, 24 further out: a twentieth of the width more either way.
        assert_eq!(drag(&mut t, at(96.0 + 288.0, -54.0), at(96.0 + 312.0, -54.0)), ["Resize Mask"]);
        near(get(&t, "Width"), 65.0);
        near(get(&t, "Height"), 60.0);
        // Its corner twice as far from its middle.
        assert_eq!(drag(&mut t, at(96.0 + 312.0, -54.0 + 162.0), at(96.0 + 624.0, -54.0 + 324.0)), ["Resize Mask"]);
        near(get(&t, "Scale"), 200.0);
        // Nothing is moved from outside it.
        let mut t = track("Mask", &[]);
        assert_eq!(drag(&mut t, at(400.0, 200.0), at(0.0, 0.0)), [""; 0]);
        near(get(&t, "X"), 0.0);
    }

    #[test]
    fn it_is_turned_by_the_ring_above_it_and_moved_as_it_is_turned() {
        let mut t = track("Mask", &[("Shape", mask::RECTANGLE as f32)]);
        let top = 162.0 + TURN_AWAY;
        assert_eq!(drag(&mut t, at(0.0, -top), at(top, 0.0)), ["Rotate Mask"]);
        near(get(&t, "Rotation"), 90.0);
        // Its right side is below now, and what is dragged down makes it wider.
        drag(&mut t, at(0.0, 288.0), at(0.0, 312.0));
        near(get(&t, "Width"), 65.0);
        // From 90 back to about 50, by 15s with Shift.
        let to = 50.0f32.to_radians();
        drag_with(&mut t, 16.0 / 9.0, at(top, 0.0), at(to.sin() * top, -to.cos() * top), false, Modifiers::SHIFT);
        near(get(&t, "Rotation"), 45.0);
    }

    #[test]
    fn feathers_and_corners_have_rings_of_their_own() {
        let mut t = track("Mask", &[("Shape", mask::RECTANGLE as f32)]);
        // Half the lines of a 1080-line picture: 20 here are 40 px.
        assert_eq!(drag(&mut t, at(144.0, 162.0 + FEATHER_AWAY), at(144.0, 182.0 + FEATHER_AWAY)), ["Feather Mask"]);
        assert_eq!(drag(&mut t, at(144.0, 162.0 - FEATHER_AWAY), at(144.0, 152.0 - FEATHER_AWAY)), ["Feather Mask"]);
        near(get(&t, "Feather Out"), 40.0);
        near(get(&t, "Feather In"), 20.0);
        // The corner's, in by half the shorter side's half.
        assert_eq!(drag(&mut t, at(288.0 - FEATHER_AWAY, FEATHER_AWAY - 162.0), at(288.0 - FEATHER_AWAY - 81.0, FEATHER_AWAY - 81.0)), ["Round Mask"]);
        near(get(&t, "Corner"), 50.0);
        // A line's, by the line.
        let mut t = track("Mask", &[("Shape", mask::LINE as f32)]);
        drag(&mut t, at(FEATHER_AWAY, 81.0), at(FEATHER_AWAY + 50.0, 81.0));
        near(get(&t, "Feather Out"), 100.0);
        drag(&mut t, at(0.0, -40.0), at(-240.0, 10.0));
        near(get(&t, "X"), -50.0);
    }

    #[test]
    fn a_paths_points_are_dragged_added_curved_and_taken_out() {
        let mut t = track("Mask", &[("Shape", mask::PATH as f32)]);
        // Its box's first corner, top left: 240 and 135 from the middle.
        assert_eq!(drag(&mut t, at(-240.0, -135.0), at(-288.0, -135.0)), ["Move Mask Point"]);
        near(get(&t, "Point 1 X"), -60.0);
        near(get(&t, "Point 1 Y"), 50.0);
        assert_eq!(click(&mut t, at(240.0, 20.0), PointerButton::Primary, 2), ["Add Mask Point"]);
        assert_eq!(t.mask_points(DEVICE), 5);
        near(get(&t, "Point 3 X"), 50.0);
        near(get(&t, "Point 3 Y"), -20.0 / 270.0 * 100.0);
        assert_eq!(click(&mut t, at(240.0, 20.0), PointerButton::Primary, 2), ["Curve Mask Point"]);
        near(get(&t, "Point 3 Curve"), 100.0);
        assert_eq!(click(&mut t, at(240.0, 20.0), PointerButton::Secondary, 1), ["Remove Mask Point"]);
        assert_eq!(t.mask_points(DEVICE), 4);
        near(get(&t, "Point 3 Y"), -50.0);
        // Halfway from its last point round to the first.
        assert_eq!(add_point_after(&mut t, DEVICE, 3, 0.0, 16.0 / 9.0), Some(4));
        near(get(&t, "Point 5 X"), -55.0);
        near(get(&t, "Point 5 Y"), 0.0);
    }

    #[test]
    fn a_transform_moves_its_picture_under_the_pointer() {
        // A square picture, tilted away and pushed back: 540 wide before that.
        let mut t = track("Transform", &[("Z", -50.0), ("Rotation X", 30.0), ("Rotation Y", 20.0), ("Scale", 80.0)]);
        let middle = |t: &Track| {
            let corners = crate::compositor::corners([960, 540], &Camera::default(), 1.0, &look::look(t, 0.0, &Default::default()).effects.iter().filter_map(|e| if let crate::compositor::Effect::Transform(t) = e { Some(*t) } else { None }).collect::<Vec<_>>()).unwrap();
            let plane = Plane::new(corners);
            let p = plane.lies([0.5, 0.5]).unwrap();
            (CANVAS.min + vec2(p[0], p[1]), corners.map(|c| CANVAS.min + vec2(c[0], c[1])))
        };
        let to = at(130.0, -70.0);
        let (from, _) = middle(&t);
        assert_eq!(drag_with(&mut t, 1.0, from, to, false, Modifiers::NONE), ["Move Transform"]);
        assert!(middle(&t).0.distance(to) < 0.5, "its middle is where it was dragged to: {:?}, not {to:?}", middle(&t).0);
        // A corner pulled on out from the middle comes along, tilted as the picture is.
        let (centre, corners) = middle(&t);
        let far = centre + (corners[2] - centre) * 1.2;
        assert_eq!(drag_with(&mut t, 1.0, corners[2], far, false, Modifiers::NONE), ["Resize Transform"]);
        assert!(middle(&t).1[2].distance(far) < 1.0, "{:?}, not {far:?}", middle(&t).1[2]);
        assert!(get(&t, "Scale") > 90.0);
    }

    #[test]
    fn what_is_automated_moves_by_its_lane_and_not_while_the_song_plays() {
        let mut t = track("Mask", &[]);
        let x = ParamTarget::Device { device: DEVICE, param: mask::X };
        let lane = t.ensure_lane(x);
        t.automation[lane].points = vec![AutomationPoint::new(0.0, 0.5), AutomationPoint::new(4.0, 0.5)];
        drag_with(&mut t, 16.0 / 9.0, at(0.0, 0.0), at(96.0, -54.0), true, Modifiers::NONE);
        assert_eq!((t.automation[lane].points[0].value, get(&t, "X")), (0.5, 0.0), "as its automation has it");
        near(get(&t, "Y"), 20.0);
        drag(&mut t, at(0.0, -54.0), at(96.0, -54.0));
        near(get(&t, "X"), 20.0);
        assert_eq!(t.automation[lane].points.len(), 2, "by the point that is there");
    }
}
