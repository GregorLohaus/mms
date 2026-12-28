//! Slices in the editors: painted over a clip's content, and a strip of them to move, trim,
//! re-point, duplicate, copy, cut, paste, reverse and crossfade (see `model::Slices`).

use std::collections::BTreeSet;

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2};

use super::axis::TimeAxis;
use super::gain_drag::GainDrag;
use super::slip_drag::SlipDrag;
use super::clip_editor::Span;
use super::theme;
use crate::keymap::{self, Action};
use crate::model::{Clip, ClipKind, Project, Slice, Slices, Uid, fade_curve};
use crate::session::{Focus, Session};

/// A clip's slices from `from` to `to` of its content: a line where each starts and ends, with
/// `fades`, the clip's own edges, their fades and crossfades (an X across each) but for those at
/// these edges, which are the clip's (see `paint_fades`), and the parts played backwards marked.
#[allow(clippy::too_many_arguments)]
pub fn paint_segments(painter: &Painter, rect: Rect, slices: &Slices, from: f64, to: f64, x: &dyn Fn(f64) -> f32, color: Color32, fades: Option<(f64, f64)>) {
    let visible = painter.clip_rect().intersect(rect);
    for (g, slice) in slices.parts(from, to) {
        let (x0, x1) = (x(g.start).max(visible.left()), x(g.end).min(visible.right()));
        if g.reversed && x1 > x0 {
            painter.rect_filled(Rect::from_x_y_ranges(x0..=x1, rect.y_range()), 0.0, theme::violet().gamma_multiply(0.14));
            painter.line_segment([pos2(x0, rect.top() + 1.0), pos2(x1, rect.top() + 1.0)], Stroke::new(2.0_f32, theme::violet().gamma_multiply(0.8)));
            if x1 - x0 > 46.0 && rect.height() > 24.0 {
                painter.text(pos2(x0 + 4.0, rect.bottom() - 3.0), Align2::LEFT_BOTTOM, "◀ Reversed", FontId::proportional(9.5), theme::violet());
            }
        }
        let Some(s) = slice else { continue };
        for edge in [s.start, s.end()] {
            let px = x(edge).round() + 0.5;
            if edge > from + 1e-9 && edge < to - 1e-9 && px >= visible.left() && px <= visible.right() {
                painter.line_segment([pos2(px, rect.top()), pos2(px, rect.bottom())], Stroke::new(1.0_f32, color));
            }
        }
    }
    let Some(edges) = fades else { return };
    let inside = painter.with_clip_rect(Rect::from_x_y_ranges(x(from)..=x(to), rect.y_range()).intersect(painter.clip_rect()));
    for (stretch, _) in slices.stretches(from, to, edges) {
        if stretch.fade_in > 1e-9 {
            paint_fade(&inside, rect, x(stretch.from), x(stretch.from + stretch.fade_in), true, color);
        }
        if stretch.fade_out > 1e-9 {
            paint_fade(&inside, rect, x(stretch.to - stretch.fade_out), x(stretch.to), false, color);
        }
    }
}

pub fn paint_fade(painter: &Painter, rect: Rect, x0: f32, x1: f32, rising: bool, color: Color32) {
    if x1 - x0 < 0.5 || x1 < painter.clip_rect().left() || x0 > painter.clip_rect().right() {
        return;
    }
    let steps = ((x1 - x0) / 3.0).clamp(4.0, 64.0) as usize;
    let mut line = Vec::with_capacity(steps + 1);
    let mut shade = Mesh::default();
    let dark = Color32::from_black_alpha(80);
    for k in 0..=steps {
        let t = k as f64 / steps as f64;
        let px = x0 + (x1 - x0) * t as f32;
        let gain = fade_curve(if rising { t } else { 1.0 - t }) as f32;
        let y = rect.bottom() - gain * rect.height();
        line.push(pos2(px, y));
        shade.colored_vertex(pos2(px, rect.top()), dark);
        shade.colored_vertex(pos2(px, y), dark);
        if k > 0 {
            let i = (k as u32) * 2;
            shade.add_triangle(i - 2, i - 1, i);
            shade.add_triangle(i - 1, i, i + 1);
        }
    }
    painter.add(shade);
    painter.add(Shape::line(line, Stroke::new(1.2_f32, color)));
}

/// The fades of `clip` over `rect`, a stretch of it in which `x` says where each moment of its content is.
pub fn paint_fades(painter: &Painter, rect: Rect, clip: &Clip, x: &dyn Fn(f64) -> f32, color: Color32) {
    let ((fin, fout), (a, b)) = (clip.fades(), clip.visible_content());
    let inside = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    if fin > 1e-9 {
        paint_fade(&inside, rect, x(a), x(a + fin), true, color);
    }
    if fout > 1e-9 {
        paint_fade(&inside, rect, x(b - fout), x(b), false, color);
    }
}

/// A clip shown in the strip: where its content shows (see `clip_editor::spans`) and its colour.
pub struct Lane<'a> {
    pub id: Uid,
    pub spans: &'a [Span],
    pub color: Color32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Grab {
    Move,
    Start,
    End,
    /// The edge where it meets the slice after: both change length.
    Meet(u32),
    FadeIn,
    FadeOut,
    /// The crossfade with the slice after, where they meet.
    Crossfade(u32),
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    clip: Uid,
    slice: u32,
    shift: f64,
    grab: Grab,
    /// Where the pointer was, in song beats, and the slice's start then.
    from: f64,
    start: f64,
    meet: f64,
    /// A slice moved (or copied) goes where it was dragged to when it is let go: until then it
    /// shows there, and nothing under it changes.
    to: Option<f64>,
    copy: bool,
}

const EDGE: f32 = 5.0;
/// How near a fade dot or crossfade diamond takes the pointer.
const HANDLE_REACH: f32 = 4.5;
/// How far inside its slice a fade handle stays, so the two where slices meet stand apart.
const FADE_INSET: f32 = 5.0;

/// The strip of a sliced clip's slices, one row along the editor.
#[derive(Default)]
pub struct Strip {
    drag: Option<Drag>,
    /// The slices as they were when an edge was grabbed: each step of the drag starts from them, so
    /// slices gone under one come back when it is dragged back.
    before: Option<Slices>,
    menu: Option<(Uid, u32)>,
    gain: Option<GainDrag>,
    slip: Option<SlipDrag>,
}

/// A letter for each part of the original the slices play, so slices playing the same part read
/// alike: A, B, A.
fn letters(slices: &Slices) -> Vec<(u32, String)> {
    let mut parts: Vec<(f64, f64)> = Vec::new();
    for s in slices.iter() {
        if !parts.iter().any(|p| (p.0 - s.source).abs() < 1e-6 && (p.1 - s.length).abs() < 1e-6) {
            parts.push((s.source, s.length));
        }
    }
    parts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    slices
        .iter()
        .map(|s| {
            let k = parts.iter().position(|p| (p.0 - s.source).abs() < 1e-6 && (p.1 - s.length).abs() < 1e-6).unwrap_or(0);
            let letter = if k < 26 { ((b'A' + k as u8) as char).to_string() } else { format!("{}", k + 1) };
            (s.id, if s.reversed { format!("◀ {letter}") } else { letter })
        })
        .collect()
}

/// The slices that meet, as (left, right, where they meet).
fn meetings(slices: &Slices) -> Vec<(u32, u32, f64)> {
    let list: &[Slice] = slices;
    list.windows(2).filter(|w| (w[0].end() - w[1].start).abs() < 1e-9).map(|w| (w[0].id, w[1].id, w[1].start)).collect()
}

impl Strip {
    /// The strip along `rect` for the sliced ones of `lanes`. With `fades`, slices fade at their
    /// edges (audio and video); with `crossfades`, those that meet crossfade (pictures too).
    /// Returns what was done.
    #[allow(clippy::too_many_arguments)]
    pub fn show(&mut self, ui: &mut Ui, rect: Rect, axis: &TimeAxis, project: &mut Project, session: &mut Session, lanes: &[Lane], fades: bool, crossfades: bool) -> Option<&'static str> {
        let picked_before = session.slices.clone();
        let done = self.strip(ui, rect, axis, project, session, lanes, fades, crossfades);
        clear_time_on_pick(session, &picked_before);
        done
    }

    #[allow(clippy::too_many_arguments)]
    fn strip(&mut self, ui: &mut Ui, rect: Rect, axis: &TimeAxis, project: &mut Project, session: &mut Session, lanes: &[Lane], fades: bool, crossfades: bool) -> Option<&'static str> {
        // Each strip its own: an editor shows one per lane of clips.
        let strip_id = ui.id().with(("slice_strip", lanes.iter().map(|l| l.id.0).collect::<Vec<_>>()));
        let response = ui.interact(rect, strip_id, Sense::click_and_drag());
        super::widgets::name_area(&response, "Slices");
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::panel_dark());
        let bypass = keymap::active(ui, Action::SnapBypass);
        let snap = session.grid.snap(axis.px_per_beat);
        let handle_y = rect.top() + 4.0;

        // Everything that can be grabbed, nearest first by kind: handles, then edges, then bodies.
        type Hit = (Uid, u32, f64, Grab);
        let mut handles: Vec<(Pos2, Hit)> = Vec::new();
        let mut edges: Vec<(f32, Hit)> = Vec::new();
        let mut bodies: Vec<(Rect, Hit)> = Vec::new();
        for lane in lanes {
            let Some(clip) = project.clip(lane.id) else { continue };
            let slices = clip.content.slices();
            if slices.is_empty() {
                continue;
            }
            let picked = session.slices.as_ref().filter(|s| s.0 == lane.id).map(|s| s.1.clone()).unwrap_or_default();
            let names = letters(slices);
            // The fade at the clip's own edge is the clip's, with its handle in the lane.
            let (first, last) = slices.at_edges(clip.visible_content());
            let is = |edge: Option<&Slice>, s: &Slice| edge.is_some_and(|e| e.id == s.id);
            // Slices are in the clip's content, laid out on its axis.
            let grid = axis.for_clip(clip);
            for span in lane.spans {
                let within = |c: f64| (c + span.shift).clamp(span.start, span.end);
                let x = |c: f64| grid.x_written(within(c));
                for s in slices.iter() {
                    let (x0, x1) = (x(s.start), x(s.end()));
                    if x1 - x0 < 1.0 {
                        continue;
                    }
                    let block = Rect::from_x_y_ranges(x0..=x1, rect.top() + 1.0..=rect.bottom() - 1.0);
                    let selected = picked.contains(&s.id);
                    // One colour, brighter when picked; a line's gap before it parts it from the one it meets.
                    let shown = Rect::from_x_y_ranges((x0 + 1.0).min(x1)..=x1, block.y_range());
                    painter.rect_filled(shown, 0.0, lane.color.gamma_multiply(if selected { 0.95 } else { 0.6 }));
                    if let Some((_, name)) = names.iter().find(|n| n.0 == s.id) {
                        painter.with_clip_rect(block.intersect(rect)).text(pos2(block.left() + 4.0, block.center().y), Align2::LEFT_CENTER, name, FontId::proportional(9.5), theme::contrast_text(lane.color));
                    }
                    let hit = |grab| (lane.id, s.id, span.shift, grab);
                    bodies.push((block, hit(Grab::Move)));
                    // Where it meets the slice before, the edge is theirs together (see below).
                    if !slices.iter().any(|o| (o.end() - s.start).abs() < 1e-9) {
                        edges.push((x0, hit(Grab::Start)));
                    }
                    match slices.iter().find(|o| (o.start - s.end()).abs() < 1e-9) {
                        Some(next) => edges.push((x1, hit(Grab::Meet(next.id)))),
                        None => edges.push((x1, hit(Grab::End))),
                    }
                    if fades {
                        // At the fade's end, but never on the slice's edge.
                        let inset = FADE_INSET.min((x1 - x0) / 3.0);
                        if !is(first, s) {
                            handles.push((pos2(x(s.start + s.fade_in).max(x0 + inset), handle_y), hit(Grab::FadeIn)));
                        }
                        if !is(last, s) {
                            handles.push((pos2(x(s.end() - s.fade_out).min(x1 - inset), handle_y), hit(Grab::FadeOut)));
                        }
                    }
                }
                if crossfades {
                    for (l, r, meet) in meetings(slices) {
                        // Along the strip's bottom, under the two slices' fade dots at its top.
                        let p = pos2(x(meet), rect.bottom() - 4.5);
                        handles.push((p, (lane.id, l, span.shift, Grab::Crossfade(r))));
                        let length = slices.crossfade_in(r);
                        if length > 1e-9 {
                            // A crossfade: an X across where both play, centred on the cut.
                            let (a, b) = (x(meet - length / 2.0), x(meet + length / 2.0));
                            let stroke = Stroke::new(1.0_f32, theme::text().gamma_multiply(0.7));
                            painter.line_segment([pos2(a, rect.top() + 2.0), pos2(b, rect.bottom() - 2.0)], stroke);
                            painter.line_segment([pos2(a, rect.bottom() - 2.0), pos2(b, rect.top() + 2.0)], stroke);
                        }
                    }
                }
            }
        }
        for (p, hit) in &handles {
            let crossfade = matches!(hit.3, Grab::Crossfade(_));
            if crossfade {
                painter.add(Shape::convex_polygon(vec![pos2(p.x, p.y - 3.5), pos2(p.x + 3.5, p.y), pos2(p.x, p.y + 3.5), pos2(p.x - 3.5, p.y)], theme::text(), Stroke::NONE));
            } else {
                painter.circle_filled(*p, 2.5, theme::text().gamma_multiply(0.8));
            }
        }
        let find = |pos: Pos2| -> Option<Hit> {
            let near = |a: f32, b: f32| (a - b).abs();
            handles
                .iter()
                .filter(|h| h.0.distance(pos) <= HANDLE_REACH)
                .min_by(|a, b| a.0.distance(pos).total_cmp(&b.0.distance(pos)))
                .map(|h| h.1)
                .or_else(|| edges.iter().filter(|e| near(e.0, pos.x) <= EDGE && pos.y > rect.top() + 7.0).min_by(|a, b| near(a.0, pos.x).total_cmp(&near(b.0, pos.x))).map(|e| e.1))
                .or_else(|| bodies.iter().rev().find(|b| b.0.contains(pos)).map(|b| b.1))
        };

        if let Some(pos) = response.hover_pos() {
            match find(pos).map(|h| h.3) {
                Some(Grab::Move) => ui.ctx().set_cursor_icon(match keymap::gesture_held(ui, &[Action::Slip, Action::CopyDrag, Action::ClipGain]) {
                    Some(Action::Slip) => CursorIcon::ResizeHorizontal,
                    Some(Action::ClipGain) => CursorIcon::ResizeVertical,
                    _ => CursorIcon::Grab,
                }),
                Some(_) => ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal),
                None => {}
            }
        }
        let mut done = None;
        if response.is_pointer_button_down_on() || response.clicked() {
            session.focus = Focus::Editor;
        }
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            match find(pos) {
                Some((clip, slice, _, _)) => {
                    let add = keymap::active(ui, Action::AddToSelection);
                    match &mut session.slices {
                        Some((c, ids)) if *c == clip && add => {
                            if !ids.remove(&slice) {
                                ids.insert(slice);
                            }
                        }
                        _ => session.slices = Some((clip, BTreeSet::from([slice]))),
                    }
                    session.selection.notes.clear();
                }
                None => session.slices = None,
            }
        }
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && let Some((clip, slice, shift, grab)) = find(origin)
            && let Some(at) = project.clip(clip).map(|c| axis.for_clip(c).written(origin.x) - shift)
        {
            let gesture = keymap::gesture_held(ui, &[Action::Slip, Action::CopyDrag, Action::ClipGain]).filter(|_| grab == Grab::Move);
            if gesture == Some(Action::ClipGain) {
                self.gain = GainDrag::start(project, session, clip, at, origin.y);
            } else if gesture == Some(Action::Slip) {
                self.slip = Some(SlipDrag::start(project, session, clip, Some(slice), axis.beat(origin.x)));
            } else if let Some(c) = project.clip_mut(clip) {
                let copy = gesture == Some(Action::CopyDrag);
                let grid = axis.for_clip(c);
                let slices = c.content.slices_mut();
                let s = slices.get(slice).copied();
                let meet = match grab {
                    Grab::Crossfade(r) => meetings(slices).into_iter().find(|m| m.0 == slice && m.1 == r).map_or(0.0, |m| m.2),
                    _ => 0.0,
                };
                if let Some(s) = s {
                    self.before = matches!(grab, Grab::Start | Grab::End | Grab::Meet(_)).then(|| slices.clone());
                    self.drag = Some(Drag { clip, slice, shift, grab, from: grid.written(origin.x), start: s.start, meet, to: None, copy });
                    session.slices = Some((clip, BTreeSet::from([slice])));
                }
            }
        }
        if let (Some(gain), Some(pos)) = (&self.gain, response.interact_pointer_pos().filter(|_| response.dragged())) {
            done = Some(gain.drag(ui.ctx(), project, pos.y));
        }
        if let (Some(slip), Some(pos)) = (&self.slip, response.interact_pointer_pos().filter(|_| response.dragged())) {
            done = Some(slip.drag(project, snap.apply(axis.beat(pos.x) - slip.from(), bypass), &mut |_| None));
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if let Some(d) = self.drag
            && let Some(pos) = response.interact_pointer_pos()
            && response.dragged()
            && let Some(c) = project.clip_mut(d.clip)
        {
            let beat = axis.for_clip(c).written(pos.x);
            let content = snap.apply(beat, bypass) - d.shift;
            let (lo, hi) = c.visible_content();
            // An edge goes no further than the clip's content does: past it nothing is heard.
            let edge = content.clamp(lo, hi);
            let slices = c.content.slices_mut();
            if let Some(before) = &self.before {
                *slices = before.clone();
            }
            let label = match d.grab {
                // Within the clip's content, where it can be heard.
                Grab::Move => {
                    let length = slices.get(d.slice).map_or(0.0, |s| s.length);
                    let to = (snap.apply(d.start + d.shift + (beat - d.from), bypass) - d.shift).clamp(lo, (hi - length).max(lo));
                    self.drag = Some(Drag { to: Some(to), ..d });
                    ""
                }
                Grab::Start => {
                    slices.trim_start(d.slice, edge);
                    "Trim Slice"
                }
                Grab::End => {
                    slices.trim_end(d.slice, edge);
                    "Trim Slice"
                }
                Grab::Meet(right) => {
                    slices.move_meeting(d.slice, right, edge);
                    "Trim Slices"
                }
                // Fades and crossfades end on the grid, as edges do, unless snapping is bypassed.
                Grab::FadeIn => {
                    let start = slices.get(d.slice).map_or(0.0, |s| s.start);
                    slices.set_fades(d.slice, Some(content - start), None);
                    "Fade"
                }
                Grab::FadeOut => {
                    let end = slices.get(d.slice).map_or(0.0, |s| s.end());
                    slices.set_fades(d.slice, None, Some(end - content));
                    "Fade"
                }
                Grab::Crossfade(right) => {
                    slices.crossfade(d.slice, right, 2.0 * (content - d.meet).abs());
                    "Crossfade"
                }
            };
            if !label.is_empty() {
                done = Some(label);
            }
            ui.ctx().set_cursor_icon(if d.grab == Grab::Move { CursorIcon::Grabbing } else { CursorIcon::ResizeHorizontal });
        }
        // Where a moved slice will go: drawn there over the others.
        if let Some(Drag { clip, slice, shift, to: Some(to), .. }) = self.drag
            && let Some(c) = project.clip(clip)
            && let Some(s) = c.content.slices().get(slice)
            && let Some(lane) = lanes.iter().find(|l| l.id == clip)
        {
            let grid = axis.for_clip(c);
            let ghost = Rect::from_x_y_ranges(grid.x_written(to + shift)..=grid.x_written(to + shift + s.length), rect.top() + 1.0..=rect.bottom() - 1.0);
            painter.rect_filled(ghost, 0.0, lane.color.gamma_multiply(0.9));
        }
        if response.drag_stopped() {
            if let Some(Drag { clip, slice, to: Some(to), copy, .. }) = self.drag
                && let Some(c) = project.clip_mut(clip)
            {
                let slices = c.content.slices_mut();
                if copy {
                    if let Some(made) = slices.duplicate(slice, to) {
                        session.slices = Some((clip, BTreeSet::from([made])));
                        done = Some("Duplicate Slice");
                    }
                } else if slices.place(slice, to) {
                    done = Some("Move Slice");
                }
            }
            self.drag = None;
            self.gain = None;
            self.slip = None;
            self.before = None;
        }

        if response.secondary_clicked() {
            self.menu = response.interact_pointer_pos().and_then(find).map(|h| (h.0, h.1));
            if let Some((clip, slice)) = self.menu {
                session.slices = Some((clip, BTreeSet::from([slice])));
            }
        }
        if let Some((clip, slice)) = self.menu {
            #[derive(Clone, Copy)]
            enum Pick {
                Reverse,
                Duplicate,
                Unlink,
                Link,
                Copy,
                Uncrossfade,
                Delete,
                Unslice,
            }
            let crossfaded = crossfades && project.clip(clip).is_some_and(|c| c.content.slices().crossfade_in(slice) + c.content.slices().crossfade_out(slice) > 0.0);
            // A file's slices play the file as it is: only notes and frames can be a slice's own.
            let own_material = project.clip(clip).is_some_and(|c| matches!(c.content.material(0.0, 0.0), crate::model::Material::Notes(_) | crate::model::Material::Frames(_)));
            // The other slices picked in this clip, to share this one's material.
            let others: Vec<u32> = match &session.slices {
                Some((c, ids)) if *c == clip => ids.iter().copied().filter(|id| *id != slice).collect(),
                _ => Vec::new(),
            };
            let mut pick = None;
            egui::Popup::context_menu(&response).id(strip_id.with("menu")).show(|ui| {
                use super::widgets::menu_item;
                let mut item = |ui: &mut Ui, text: String, choice: Pick| {
                    if menu_item(ui, text).clicked() {
                        pick = Some(choice);
                        ui.close();
                    }
                };
                item(ui, format!("Reverse ({})", keymap::text(Action::Reverse)), Pick::Reverse);
                item(ui, format!("Duplicate, Linked ({})", keymap::text(Action::SliceDuplicate)), Pick::Duplicate);
                if own_material {
                    let text = if others.is_empty() { "Unlink: Its Own Copy".to_string() } else { format!("Unlink the {} Picked: Each Its Own Copy", others.len() + 1) };
                    item(ui, text, Pick::Unlink);
                }
                if !others.is_empty() {
                    let n = others.len();
                    item(ui, format!("Link the {n} Picked to This: Play What It Plays"), Pick::Link);
                }
                item(ui, format!("Copy ({})", keymap::text(Action::SliceCopy)), Pick::Copy);
                if crossfaded {
                    item(ui, "Remove Crossfades".into(), Pick::Uncrossfade);
                }
                item(ui, format!("Delete ({})", keymap::text(Action::SliceDelete)), Pick::Delete);
                item(ui, "Unslice: Play the Original".into(), Pick::Unslice);
            });
            if let Some(pick) = pick
                && let Some(c) = project.clip_mut(clip)
            {
                if let Pick::Copy = pick {
                    session.slice_clipboard = c.copy_slices(&BTreeSet::from([slice]));
                }
                if let Pick::Unlink = pick
                    && c.unlink_slices(std::iter::once(slice).chain(others.iter().copied()))
                {
                    done = Some(if others.is_empty() { "Unlink Slice" } else { "Unlink Slices" });
                }
                let slices = c.content.slices_mut();
                done = match pick {
                    Pick::Reverse => slices.flip(slice).then_some("Reverse"),
                    Pick::Duplicate => slices.get(slice).map(|x| x.end()).and_then(|at| slices.duplicate(slice, at)).map(|_| "Duplicate Slice"),
                    Pick::Copy => None,
                    Pick::Unlink => done,
                    Pick::Link => slices.link(slice, &others).then_some("Link Slices"),
                    Pick::Uncrossfade => {
                        let pairs: Vec<(u32, u32)> = meetings(slices).into_iter().filter(|m| m.0 == slice || m.1 == slice).map(|m| (m.0, m.1)).collect();
                        for (l, r) in pairs {
                            slices.crossfade(l, r, 0.0);
                        }
                        Some("Crossfade")
                    }
                    Pick::Delete => {
                        session.slices = None;
                        slices.remove(slice).then_some("Delete Slice")
                    }
                    Pick::Unslice => {
                        session.slices = None;
                        slices.clear();
                        Some("Clear Slices")
                    }
                };
                self.menu = None;
            } else if !egui::Popup::is_id_open(ui.ctx(), strip_id.with("menu")) && !response.secondary_clicked() {
                self.menu = None;
            }
        }
        done
    }
}

/// The picked slices' shortcuts: copy, cut, paste (at the playhead, else after them), duplicate,
/// delete and reverse. Taken before the editor's own, while slices are picked. Returns what was
/// done.
pub fn keys(ui: &Ui, project: &mut Project, session: &mut Session) -> Option<&'static str> {
    let picked_before = session.slices.clone();
    let done = slice_keys(ui, project, session);
    clear_time_on_pick(session, &picked_before);
    done
}

/// Picked slices and a time range inside clips are two ways to say what the editor's keys work on
/// (Copy copies one or the other): picking slices lets go of the time range, as making a time range
/// lets go of the picked slices (see `time_tools::time_drag`).
fn clear_time_on_pick(session: &mut Session, before: &Option<(Uid, BTreeSet<u32>)>) {
    if session.slices.is_some() && session.slices != *before {
        session.selection.time = None;
    }
}

/// Said when slices a file plays can't be joined.
pub const CANT_JOIN: &str = "These don't play on from each other: select the time they are in, or all of the clip's, to join them into a new file";

fn slice_keys(ui: &Ui, project: &mut Project, session: &mut Session) -> Option<&'static str> {
    let (clip, ids) = session.slices.clone()?;
    if ids.is_empty() || session.focus != Focus::Editor || ui.ctx().wants_keyboard_input() {
        return None;
    }
    let pressed = |action| ui.ctx().input_mut(|i| keymap::pressed(i, action));
    let playhead = session.transport.playhead;
    let written = project.written_beat(project.clip(clip)?, playhead);
    let c = project.clip_mut(clip)?;
    let at_playhead = (playhead >= c.start && playhead < c.end()).then(|| c.content_at(written - c.start));
    let picked: Vec<Slice> = c.content.slices().iter().filter(|s| ids.contains(&s.id)).copied().collect();
    let after = picked.iter().map(|s| s.end()).fold(f64::MIN, f64::max);
    // Copied and pasted slices get what they play of their own; duplicates share it.
    if pressed(Action::SliceCopy) {
        session.slice_clipboard = c.copy_slices(&ids);
        return None;
    }
    if pressed(Action::SlicePaste) && !session.slice_clipboard.slices.is_empty() {
        let made = c.paste_slices(&session.slice_clipboard, at_playhead.unwrap_or(after));
        session.slices = Some((clip, made.into_iter().collect()));
        return Some("Paste Slices");
    }
    if pressed(Action::SliceJoin) {
        return match c.join_slices(&ids.iter().copied().collect::<Vec<_>>()) {
            Some(joined) => {
                session.slices = Some((clip, BTreeSet::from([joined])));
                Some("Join Slices")
            }
            None => {
                // All that a clip plays joins into a file, as the time it is in does.
                let (a, b) = c.visible_content();
                let all = c.active_loop().is_none() && c.kind() == ClipKind::Audio && ids.len() > 1 && c.content.slices().iter().all(|s| ids.contains(&s.id) || s.end() <= a + 1e-9 || s.start >= b - 1e-9);
                let join = all.then(|| crate::joining::Join::whole(project, clip)).flatten();
                if let Err(why) = join.map_or(Err(CANT_JOIN.into()), |j| j.ask(project, session)) {
                    session.status = Some((why, std::time::Instant::now()));
                }
                None
            }
        };
    }
    if pressed(Action::SliceCut) {
        session.slice_clipboard = c.copy_slices(&ids);
        c.remove_slices(&ids);
        session.slices = None;
        return Some("Cut Slices");
    }
    if pressed(Action::SliceDelete) {
        c.remove_slices(&ids);
        session.slices = None;
        return Some("Delete Slice");
    }
    let slices = c.content.slices_mut();
    if pressed(Action::SliceDuplicate) {
        let made = slices.paste(&picked, after);
        session.slices = Some((clip, made.into_iter().collect()));
        return Some("Duplicate Slice");
    }
    if pressed(Action::Reverse) {
        for id in &ids {
            slices.flip(*id);
        }
        return Some("Reverse");
    }
    None
}

/// The slice of `clip` at `content`, picked as a click on it in the editor picks it: none when the
/// clip isn't sliced.
pub fn pick_at(session: &mut Session, clip: &Clip, content: f64, add: bool) {
    let Some(s) = clip.content.slices().at(content) else { return };
    session.selection.time = None;
    match &mut session.slices {
        Some((c, ids)) if *c == clip.id && add => {
            ids.insert(s.id);
        }
        _ => session.slices = Some((clip.id, BTreeSet::from([s.id]))),
    }
}
