//! The Paint panel: draws the frame of an animation clip at the playhead's grid step, with the
//! nearest frame before it in light blue and the nearest after it in light red, onion skins to
//! draw against, on paper or over the rest of the song. A brush, an eraser and a line, of a
//! colour, a size, some smoothing and some taper. The GPU draws the canvas, as it draws the clip
//! in the preview and the export.

use std::sync::{Arc, OnceLock};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke as Line, Ui, pos2, vec2};

use super::{theme, widgets};
use crate::compositor::{self, Effect, Image, Layer, Pixels, Scene};
use crate::keymap::{self, Action};
use crate::media_cache::MediaCache;
use crate::model::{ClipContent, ClipKind, Drawing, FRAME_ASPECT, Project, Steady, Stroke, Uid};
use crate::session::{Backdrop, Focus, PaintTool, Session, Snap};

const BEFORE: [f32; 4] = [0.35, 0.6, 1.0, 0.45];
const AFTER: [f32; 4] = [1.0, 0.42, 0.42, 0.45];
const PAPER: [u8; 4] = [236, 235, 231, 255];
/// How far the arrow keys step when nothing snaps, in beats.
const STEP: f64 = 0.25;

/// A stroke being drawn: on which clip and frame, its points so far, and the steadied pen.
#[derive(Clone)]
struct Live {
    clip: Uid,
    beat: f64,
    points: Vec<[f32; 2]>,
    steady: Steady,
}

/// The animation clip the panel paints: the one open in the editor, else the selected track's
/// under the playhead.
pub fn target(project: &Project, session: &Session) -> Option<Uid> {
    let animation = |id: Uid| project.clip(id).is_some_and(|c| c.kind() == ClipKind::Animation);
    if let Some(id) = session.selection.editor_clip.filter(|id| animation(*id)) {
        return Some(id);
    }
    let track = project.track(session.selection.track?)?;
    let at = session.transport.playhead;
    track.clips.iter().find(|c| c.kind() == ClipKind::Animation && at >= c.start && at < c.end()).map(|c| c.id)
}

/// The frame painted at the playhead, as a beat of the drawing: the frame showing there if it
/// starts within the grid step the playhead is in, else a new one where that step's first moment
/// is in the original, through the clip's slices and warp. None where no slice plays.
pub fn frame_beat(project: &Project, clip: Uid, playhead: f64, snap: Snap) -> Option<f64> {
    let c = project.clip(clip)?;
    let ClipContent::Animation(drawing) = &c.content else { return None };
    if playhead < c.start || playhead >= c.end() {
        return None;
    }
    let content = c.content_at(project.grid_beat(c, playhead) - c.start).max(0.0);
    let slices = &drawing.slices;
    let slice = slices.at(content).copied();
    if !slices.is_empty() && slice.is_none() {
        return None;
    }
    let (from, to) = slice.map_or((f64::MIN, f64::MAX), |s| (s.start, s.end()));
    let (step, step_end) = match snap {
        Snap::Grid(grid) if grid > 0.0 => {
            let step = ((content + 1e-6) / grid).floor() * grid;
            (step.max(from), (step + grid).min(to))
        }
        _ => (content, content),
    };
    let play = |at: f64| slice.map_or(at, |s| s.play(at));
    // The step's moments of the original, low first: backwards, its end comes from earlier on.
    let (now, first) = (play(content), play(step).min(play(step_end)));
    let drawn = drawing.frames.iter().rev().map(|f| f.beat).find(|&t| (first - 1e-6..=now + 1e-6).contains(&drawing.beat_of(t)));
    Some(drawn.unwrap_or_else(|| drawing.unsliced_time(first)))
}

/// Where in its content the playhead is in a sliced animation clip where no slice plays: painting
/// there fills the gap with a slice of its own. None for a warped drawing, whose new material would
/// have no frames' time to map to.
fn gap_at(project: &Project, clip: Uid, playhead: f64) -> Option<f64> {
    let c = project.clip(clip)?;
    let ClipContent::Animation(drawing) = &c.content else { return None };
    if playhead < c.start || playhead >= c.end() || drawing.slices.is_empty() || drawing.warped() {
        return None;
    }
    let content = c.content_at(playhead - c.start).max(0.0);
    drawing.slices.at(content).is_none().then_some(content)
}

/// Fills the gap at `content` of an animation clip with a slice playing frames of its own.
fn fill_gap(project: &mut Project, clip: Uid, content: f64) -> bool {
    let Some(c) = project.clip_mut(clip) else { return false };
    let bounds = c.visible_content();
    let ClipContent::Animation(drawing) = &mut c.content else { return false };
    let past = drawing.frames.last().map_or(0.0, |f| f.beat);
    drawing.slices.fill_gap(content, bounds, past).is_some()
}

/// Moves the playhead to the frame at `content` of the clip, as far from where it is as that frame
/// is from the one painted, and no further than the clip.
fn go_to(project: &Project, session: &mut Session, clip: Uid, content: f64) {
    let Some(c) = project.clip(clip) else { return };
    let playhead = session.transport.playhead;
    let now = c.content_at(playhead - c.start);
    session.transport.seek((playhead + content - now).clamp(c.start, c.end() - 1e-6));
}

fn paper() -> Arc<Vec<u8>> {
    static PAPER_PIXELS: OnceLock<Arc<Vec<u8>>> = OnceLock::new();
    PAPER_PIXELS.get_or_init(|| Arc::new(PAPER.to_vec())).clone()
}

/// The arrow keys step through frames as the clip plays them, and letters pick tools, while the
/// panel has the keyboard. The steps are in the clip's beats.
fn keys(ui: &Ui, project: &Project, session: &mut Session, clip: Uid, drawing: &Drawing) {
    if session.focus != Focus::Paint || ui.ctx().wants_keyboard_input() {
        return;
    }
    let Some(c) = project.clip(clip) else { return };
    let step = match session.snap() {
        Snap::Grid(grid) if grid > 0.0 => grid,
        _ => STEP,
    };
    let pressed = |action| ui.ctx().input_mut(|i| keymap::pressed(i, action));
    let now = c.content_at(project.grid_beat(c, session.transport.playhead) - c.start);
    let at = ((now + 1e-6) / step).floor() * step;
    // Where each frame starts showing, as the clip's slices and warp play them.
    let (a, b) = c.visible_content();
    let starts: Vec<f64> = drawing.changes(a, b).into_iter().filter(|(_, f)| f.is_some()).map(|(t, _)| t).collect();
    let target = if pressed(Action::FramePrevious) {
        Some((at - step).max(0.0))
    } else if pressed(Action::FrameNext) {
        Some(at + step)
    } else if pressed(Action::DrawnPrevious) {
        starts.iter().rev().find(|t| **t < now - 1e-6).copied()
    } else if pressed(Action::DrawnNext) {
        starts.iter().find(|t| **t > now + 1e-6).copied()
    } else {
        None
    };
    if let Some(target) = target {
        go_to(project, session, clip, target);
    }
    for (action, tool) in [(Action::PaintBrush, PaintTool::Brush), (Action::PaintEraser, PaintTool::Eraser), (Action::PaintLine, PaintTool::Line)] {
        if pressed(action) {
            session.brush.tool = tool;
        }
    }
    if pressed(Action::PaintSong) {
        session.brush.backdrop = if session.brush.backdrop == Backdrop::Song { Backdrop::Paper } else { Backdrop::Song };
    }
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session, media: &mut MediaCache) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let whole = ui.available_rect_before_wrap();
    if ui.rect_contains_pointer(whole) && ui.input(|i| i.pointer.any_pressed()) {
        session.focus = Focus::Paint;
    }
    let Some(id) = target(project, session) else {
        message(ui, "Select an animation clip to paint it, or add one: right-click a track's lane → New Animation Clip");
        return;
    };
    let Some(clip) = project.clip(id) else { return };
    let (name, track) = (clip.name.clone(), project.clip_track(id).map(|t| t.id));
    let beat = frame_beat(project, id, session.transport.playhead, session.snap());
    let ClipContent::Animation(drawing) = &clip.content else { return };
    let drawing = drawing.clone();
    if beat.is_some() {
        keys(ui, project, session, id, &drawing);
    }
    let index = beat.and_then(|b| drawing.frames.iter().position(|f| (f.beat - b).abs() < 1e-6));
    let (current, before, after) = match beat {
        Some(b) => (drawing.frame(b).map(|f| f.strokes.clone()), drawing.before(b).map(|f| f.strokes.clone()), drawing.after(b).map(|f| f.strokes.clone())),
        None => (None, None, None),
    };
    let tweens = index.is_some_and(|i| drawing.frames[i].tween);
    let mut edit = None;
    widgets::form(ui, |form| {
        form.line(|ui| {
            let what = match (beat, index) {
                (None, _) if gap_at(project, id, session.transport.playhead).is_some() => "a gap between slices".to_string(),
                (None, _) => "playhead outside the clip".to_string(),
                (Some(_), Some(i)) => format!("frame {} of {}", i + 1, drawing.frames.len()),
                (Some(_), None) => "new frame".to_string(),
            };
            let title = RichText::new(format!("PAINT · {name} · {what}")).size(10.5).color(theme::text_dim());
            widgets::line_with_buttons(ui, title, |ui| {
                if index.is_some() && widgets::segment(ui, false, "Delete Frame").on_hover_text("Take this frame away; the one before holds on").clicked() {
                    edit = Some(Edit::Delete);
                }
                let can_tween = index.is_some() && after.is_some();
                let tween = ui.add_enabled_ui(can_tween, |ui| widgets::segment(ui, tweens, "Tween")).inner;
                if tween.on_hover_text("Turn this frame into the next on the way there, its strokes paired in the order they were drawn").on_disabled_hover_text("Tween from a drawn frame that has one after it").clicked() {
                    edit = Some(Edit::Tween(!tweens));
                }
                let song = session.brush.backdrop == Backdrop::Song;
                if song {
                    let mut opacity = session.brush.song_opacity * 100.0;
                    ui.add(egui::DragValue::new(&mut opacity).range(0.0..=100.0).speed(0.5).suffix(" %"))
                        .on_hover_text("How strongly the song shows through the paper");
                    session.brush.song_opacity = opacity / 100.0;
                    ui.add_space(6.0);
                }
                let hint = format!("Paint over the rest of the song's picture, as strong as the setting beside it. {}", keymap::hint(Action::PaintSong));
                if widgets::segment(ui, song, "Song").on_hover_text(hint).clicked() {
                    session.brush.backdrop = if song { Backdrop::Paper } else { Backdrop::Song };
                }
            });
        });
        form.line(|ui| brush_controls(ui, session));
    });
    ui.add_space(-1.0);
    if let (Some(edit), Some(b), Some(ClipContent::Animation(drawing))) = (edit, beat, project.clip_mut(id).map(|c| &mut c.content)) {
        match edit {
            Edit::Delete => {
                drawing.remove_frame(b);
                session.action_label = Some("Delete Frame".into());
            }
            Edit::Tween(on) => {
                drawing.set_tween(b, on);
                session.action_label = Some(if on { "Tween Frame" } else { "Hold Frame" }.into());
            }
        }
        return;
    }

    let area = ui.available_rect_before_wrap();
    let (_, response) = ui.allocate_exact_size(area.size(), Sense::drag());
    ui.painter().rect_filled(area, 0.0, theme::panel_dark());
    let frame = fit(area.shrink(8.0));
    // Where no slice plays, the first stroke fills the gap with a slice of its own to paint in.
    let gap = gap_at(project, id, session.transport.playhead);
    let beat = match beat {
        Some(b) => Some(b),
        None if gap.is_some() && response.drag_started() => gap.filter(|c| fill_gap(project, id, *c)).and_then(|_| frame_beat(project, id, session.transport.playhead, session.snap())),
        None => None,
    };
    let Some(beat) = beat else {
        let hint = if gap.is_some() { "No slice plays here: paint to fill the gap with one of its own" } else { "Move the playhead into the clip to paint its frames" };
        ui.painter().text(area.center(), Align2::CENTER_CENTER, hint, FontId::proportional(12.0), theme::text_dim());
        return;
    };

    // The stroke being drawn, from every move of the pointer since the last frame of the screen.
    let live_key = ui.id().with("live_stroke");
    let mut live: Option<Live> = ui.data(|d| d.get_temp(live_key));
    let to_frame = |p: Pos2| [((p.x - frame.left()) / frame.width()), ((p.y - frame.top()) / frame.height())];
    let brush = session.brush;
    if response.drag_started()
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let start = to_frame(origin);
        live = Some(Live { clip: id, beat, points: vec![start], steady: Steady::new(start, brush.smoothing) });
    }
    if let Some(stroke) = live.as_mut().filter(|l| l.clip == id && (l.beat - beat).abs() < 1e-9) {
        let moves: Vec<Pos2> = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::PointerMoved(p) = e { Some(*p) } else { None }).collect());
        if brush.tool == PaintTool::Line {
            if let Some(&p) = moves.last() {
                stroke.points.truncate(1);
                stroke.points.push(to_frame(p));
            }
        } else {
            let min = 0.75 / frame.height();
            for p in moves {
                let at = stroke.steady.toward(to_frame(p));
                if stroke.points.last().is_none_or(|q| (q[0] - at[0]).hypot((q[1] - at[1]) / FRAME_ASPECT) > min) {
                    stroke.points.push(at);
                }
            }
        }
    }
    if response.drag_stopped()
        && let Some(stroke) = live.take()
    {
        let mut points = stroke.points;
        // The steadied line catches up with where the pen was let go.
        if brush.tool != PaintTool::Line
            && let Some(end) = response.interact_pointer_pos().or(ui.input(|i| i.pointer.latest_pos()))
        {
            points.push(to_frame(end));
        }
        if let Some(ClipContent::Animation(drawing)) = project.clip_mut(stroke.clip).map(|c| &mut c.content) {
            drawing.add_stroke(stroke.beat, made(&brush, points));
            session.action_label = Some(format!("Paint {}", brush.tool.label()));
        }
    }
    ui.data_mut(|d| match &live {
        Some(l) => d.insert_temp(live_key, l.clone()),
        None => d.remove::<Live>(live_key),
    });

    // The canvas, drawn by the GPU: paper or the song, the frames around in their tints, and this
    // frame with the stroke being drawn in it (so an eraser is seen taking away as it goes).
    let ppp = ui.ctx().pixels_per_point();
    let size = [((frame.width() * ppp).round() as u32).max(1), ((frame.height() * ppp).round() as u32).max(1)];
    let drawn = |slot: u64, strokes: Arc<Vec<Stroke>>, effects: Vec<Effect>| Layer { image: Image { slot, pixels: Pixels::Drawn(strokes), size }, blend: None, aspect: FRAME_ASPECT, effects, opacity: 1.0 };
    // The song faded by laying the paper over it, so it fades as one picture.
    let paper = |opacity: f32| Layer { image: Image::raw(1, paper(), [1, 1]), blend: None, aspect: FRAME_ASPECT, effects: Vec::new(), opacity };
    let mut layers = match (brush.backdrop, track) {
        (Backdrop::Song, Some(track)) => {
            let mut song = crate::ui::preview::backdrop(ui, project, session.transport.playhead, track, media, size);
            song.push(paper(1.0 - brush.song_opacity));
            song
        }
        _ => vec![paper(1.0)],
    };
    // Slots of their own, apart from the song's tracks' (which are their ids times four and up).
    let slot = |k: u64| u64::MAX - k;
    layers.extend(before.map(|s| drawn(slot(1), s, vec![Effect::Tint(BEFORE)])));
    layers.extend(after.map(|s| drawn(slot(2), s, vec![Effect::Tint(AFTER)])));
    let current = match &live {
        Some(l) => Some(Arc::new(current.iter().flat_map(|s| s.iter().cloned()).chain([made(&brush, l.points.clone())]).collect())),
        None => current,
    };
    layers.extend(current.map(|s| drawn(slot(3), s, Vec::new())));
    let scene = Scene { size, camera: compositor::Camera::default(), layers };
    let painter = ui.painter_at(area);
    match media.screen.as_mut() {
        Some(screen) => {
            let texture = screen.paint(&scene);
            painter.image(texture, frame, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        None => {
            painter.text(area.center(), Align2::CENTER_CENTER, "Painting needs a GPU", FontId::proportional(12.0), theme::text_dim());
            return;
        }
    }
    painter.rect_stroke(frame, 0.0, Line::new(1.0_f32, theme::separator()), egui::StrokeKind::Outside);
    if let Some(p) = response.hover_pos().filter(|p| frame.contains(*p)) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        let radius = (brush.size / 1080.0 * frame.height() * 0.5).max(1.0);
        painter.circle_stroke(p, radius, Line::new(1.0_f32, Color32::from_black_alpha(150)));
        painter.circle_stroke(p, radius + 1.0, Line::new(1.0_f32, Color32::from_white_alpha(150)));
    }
}

enum Edit {
    Delete,
    Tween(bool),
}

/// The stroke the brush makes through `points`.
fn made(brush: &crate::session::Brush, points: Vec<[f32; 2]>) -> Stroke {
    match brush.tool {
        PaintTool::Eraser => Stroke { color: [255, 255, 255, 255], size: brush.size, points, taper: 0.0, erase: true },
        _ => Stroke { color: brush.color, size: brush.size, points, taper: brush.taper, erase: false },
    }
}

/// The tools, then the colour, size, smoothing and taper of what they draw, as cells of a row.
fn brush_controls(ui: &mut Ui, session: &mut Session) {
    let brush = &mut session.brush;
    for tool in PaintTool::ALL {
        let key = match tool {
            PaintTool::Brush => Action::PaintBrush,
            PaintTool::Eraser => Action::PaintEraser,
            PaintTool::Line => Action::PaintLine,
        };
        if widgets::segment(ui, brush.tool == tool, tool.label()).on_hover_text(keymap::hint(key)).clicked() {
            brush.tool = tool;
        }
    }
    ui.add_space(9.0);
    if brush.tool != PaintTool::Eraser {
        let mut color = Color32::from_rgba_unmultiplied(brush.color[0], brush.color[1], brush.color[2], brush.color[3]);
        if egui::color_picker::color_edit_button_srgba(ui, &mut color, egui::color_picker::Alpha::OnlyBlend).changed() {
            brush.color = color.to_srgba_unmultiplied();
        }
        ui.add_space(6.0);
    }
    ui.add(egui::DragValue::new(&mut brush.size).range(0.5..=300.0).speed(0.2).suffix(" px").prefix("Size "))
        .on_hover_text("The width at its fullest, in pixels of a 1080-line frame");
    if brush.tool != PaintTool::Eraser {
        ui.add_space(6.0);
        let mut taper = brush.taper * 100.0;
        ui.add(egui::DragValue::new(&mut taper).range(0.0..=100.0).speed(0.5).suffix(" %").prefix("Taper "))
            .on_hover_text("How far from each end a stroke thins toward a point, as a share of its half length");
        brush.taper = taper / 100.0;
    }
    if brush.tool != PaintTool::Line {
        ui.add_space(6.0);
        let mut smoothing = brush.smoothing * 100.0;
        ui.add(egui::DragValue::new(&mut smoothing).range(0.0..=100.0).speed(0.5).suffix(" %").prefix("Smooth "))
            .on_hover_text("How much the brush steadies a shaky hand: the line follows the pen with some lag");
        brush.smoothing = smoothing / 100.0;
    }
}

/// The biggest 16:9 frame inside `rect`, in its middle.
fn fit(rect: Rect) -> Rect {
    let size = if rect.aspect_ratio() > FRAME_ASPECT { vec2(rect.height() * FRAME_ASPECT, rect.height()) } else { vec2(rect.width(), rect.width() / FRAME_ASPECT) };
    Rect::from_center_size(rect.center(), size)
}

fn message(ui: &mut Ui, text: &str) {
    ui.centered_and_justified(|ui| {
        ui.label(RichText::new(text).color(theme::text_dim()));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Stroke;

    #[test]
    fn painting_goes_into_the_frame_heard_through_the_slices() {
        let mut project = Project::empty();
        let track = project.add_track("Drawn");
        let mut clip = project.new_clip(ClipKind::Animation, 0.0, 4.0);
        let ClipContent::Animation(d) = &mut clip.content else { unreachable!() };
        for beat in [0.0, 1.0, 2.0, 3.0] {
            d.add_stroke(beat, Stroke::plain([0, 0, 0, 255], 4.0, vec![[0.5, 0.5]]));
        }
        // The first half plays backwards; the last beat is a gap.
        d.slices.reverse(0.0, 2.0, (0.0, 4.0));
        let last = d.slices.cut(3.0, (0.0, 4.0)).unwrap();
        d.slices.remove(last);
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        let grid = Snap::Grid(1.0);
        assert_eq!(frame_beat(&project, id, 0.25, grid), Some(1.0), "a quarter in, the frame of the original's second beat shows");
        assert_eq!(frame_beat(&project, id, 1.5, grid), Some(0.0));
        assert_eq!(frame_beat(&project, id, 2.5, grid), Some(2.0), "forwards again after the reversed part");
        assert_eq!(frame_beat(&project, id, 3.5, grid), None, "nothing to paint where no slice plays");
        // Painting in the gap fills it with a slice of its own, playing new frames.
        let gap = gap_at(&project, id, 3.5).unwrap();
        assert!(fill_gap(&mut project, id, gap));
        let fresh = frame_beat(&project, id, 3.5, grid).unwrap();
        assert!(fresh >= 4.0, "past every frame there is: {fresh}");
        let ClipContent::Animation(d) = &project.clip(id).unwrap().content else { unreachable!() };
        let s = d.slices.at(3.5).unwrap();
        assert_eq!((s.start, s.end()), (3.0, 4.0), "the slice fills the gap");
    }
}
