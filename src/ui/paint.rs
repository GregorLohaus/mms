//! The Paint panel: draws the frame of an animation clip at the playhead's grid step, with the
//! nearest frame before it in light blue and the nearest after it in light red, onion skins to
//! draw against. One brush, of a colour, a size and some smoothing. The GPU draws the canvas, as
//! it draws the clip in the preview and the export.

use std::sync::{Arc, OnceLock};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke as Line, Ui, pos2, vec2};

use super::{theme, widgets};
use crate::compositor::{self, Effect, Image, Layer, Pixels, Scene};
use crate::media_cache::MediaCache;
use crate::model::{ClipContent, ClipKind, FRAME_ASPECT, Project, Steady, Stroke, Uid};
use crate::session::{Session, Snap};

const BEFORE: [f32; 4] = [0.35, 0.6, 1.0, 0.45];
const AFTER: [f32; 4] = [1.0, 0.42, 0.42, 0.45];
const PAPER: [u8; 4] = [236, 235, 231, 255];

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

/// The frame painted at the playhead: its beat in the clip's content, on the grid when snapping.
pub fn frame_beat(project: &Project, clip: Uid, playhead: f64, snap: Snap) -> Option<f64> {
    let clip = project.clip(clip)?;
    if playhead < clip.start || playhead >= clip.end() {
        return None;
    }
    let content = clip.content_at(playhead - clip.start).max(0.0);
    Some(match snap {
        Snap::Grid(grid) if grid > 0.0 => ((content + 1e-6) / grid).floor() * grid,
        _ => content,
    })
}

fn paper() -> Arc<Vec<u8>> {
    static PAPER_PIXELS: OnceLock<Arc<Vec<u8>>> = OnceLock::new();
    PAPER_PIXELS.get_or_init(|| Arc::new(PAPER.to_vec())).clone()
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session, media: &mut MediaCache) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let Some(id) = target(project, session) else {
        message(ui, "Select an animation clip to paint it, or add one: right-click a track's lane → New Animation Clip");
        return;
    };
    let name = project.clip(id).map(|c| c.name.clone()).unwrap_or_default();
    let beat = frame_beat(project, id, session.transport.playhead, session.snap);
    let Some(ClipContent::Animation(drawing)) = project.clip(id).map(|c| &c.content) else { return };
    let (frames, index) = (drawing.frames.len(), beat.and_then(|b| drawing.frames.iter().position(|f| (f.beat - b).abs() < 1e-6)));
    let (current, before, after) = match beat {
        Some(b) => (drawing.frame(b).map(|f| f.strokes.clone()), drawing.before(b).map(|f| f.strokes.clone()), drawing.after(b).map(|f| f.strokes.clone())),
        None => (None, None, None),
    };
    let mut delete = false;
    widgets::form(ui, |form| {
        form.line(|ui| {
            let what = match (beat, index) {
                (None, _) => "playhead outside the clip".to_string(),
                (Some(_), Some(i)) => format!("frame {} of {frames}", i + 1),
                (Some(_), None) => "new frame".to_string(),
            };
            let title = RichText::new(format!("PAINT · {name} · {what}")).size(10.5).color(theme::text_dim());
            widgets::line_with_buttons(ui, title, |ui| {
                if index.is_some() && widgets::segment(ui, false, "Delete Frame").on_hover_text("Take this frame away; the one before holds on").clicked() {
                    delete = true;
                }
                brush_controls(ui, session);
            });
        });
    });
    ui.add_space(-1.0);
    if delete && let (Some(b), Some(ClipContent::Animation(drawing))) = (beat, project.clip_mut(id).map(|c| &mut c.content)) {
        drawing.remove_frame(b);
        session.action_label = Some("Delete Frame".into());
        return;
    }

    let area = ui.available_rect_before_wrap();
    let (_, response) = ui.allocate_exact_size(area.size(), Sense::drag());
    ui.painter().rect_filled(area, 0.0, theme::panel_dark());
    let frame = fit(area.shrink(8.0));
    let Some(beat) = beat else {
        ui.painter().text(area.center(), Align2::CENTER_CENTER, "Move the playhead into the clip to paint its frames", FontId::proportional(12.0), theme::text_dim());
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
        let min = 0.75 / frame.height();
        for p in moves {
            let at = stroke.steady.toward(to_frame(p));
            if stroke.points.last().is_none_or(|q| (q[0] - at[0]).hypot((q[1] - at[1]) * FRAME_ASPECT.recip()) > min) {
                stroke.points.push(at);
            }
        }
    }
    if response.drag_stopped()
        && let Some(stroke) = live.take()
    {
        let mut points = stroke.points;
        // The steadied line catches up with where the pen was let go.
        if let Some(end) = response.interact_pointer_pos().or(ui.input(|i| i.pointer.latest_pos())) {
            points.push(to_frame(end));
        }
        if let Some(ClipContent::Animation(drawing)) = project.clip_mut(stroke.clip).map(|c| &mut c.content) {
            drawing.add_stroke(stroke.beat, Stroke { color: brush.color, size: brush.size, points });
            session.action_label = Some("Paint Stroke".into());
        }
    }
    ui.data_mut(|d| match &live {
        Some(l) => d.insert_temp(live_key, l.clone()),
        None => d.remove::<Live>(live_key),
    });

    // The canvas, drawn by the GPU: paper, the frames around in their tints, this frame, the stroke.
    let ppp = ui.ctx().pixels_per_point();
    let size = [((frame.width() * ppp).round() as u32).max(1), ((frame.height() * ppp).round() as u32).max(1)];
    let drawn = |slot: u64, strokes: Arc<Vec<Stroke>>, effects: Vec<Effect>| Layer { image: Image { slot, pixels: Pixels::Drawn(strokes), size }, blend: None, aspect: FRAME_ASPECT, effects, opacity: 1.0 };
    let mut layers = vec![Layer { image: Image::raw(1, paper(), [1, 1]), blend: None, aspect: FRAME_ASPECT, effects: Vec::new(), opacity: 1.0 }];
    layers.extend(before.map(|s| drawn(2, s, vec![Effect::Tint(BEFORE)])));
    layers.extend(after.map(|s| drawn(3, s, vec![Effect::Tint(AFTER)])));
    layers.extend(current.map(|s| drawn(4, s, Vec::new())));
    layers.extend(live.as_ref().map(|l| drawn(5, Arc::new(vec![Stroke { color: brush.color, size: brush.size, points: l.points.clone() }]), Vec::new())));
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

/// The colour, size and smoothing of the brush, as cells of the header.
fn brush_controls(ui: &mut Ui, session: &mut Session) {
    let brush = &mut session.brush;
    let mut smoothing = brush.smoothing * 100.0;
    ui.add(egui::DragValue::new(&mut smoothing).range(0.0..=100.0).speed(0.5).suffix(" %").prefix("Smooth "))
        .on_hover_text("How much the brush steadies a shaky hand: the line follows the pen with some lag");
    brush.smoothing = smoothing / 100.0;
    ui.add_space(6.0);
    ui.add(egui::DragValue::new(&mut brush.size).range(0.5..=300.0).speed(0.2).suffix(" px").prefix("Size "))
        .on_hover_text("The brush's width, in pixels of a 1080-line frame");
    ui.add_space(6.0);
    let mut color = Color32::from_rgba_unmultiplied(brush.color[0], brush.color[1], brush.color[2], brush.color[3]);
    if egui::color_picker::color_edit_button_srgba(ui, &mut color, egui::color_picker::Alpha::OnlyBlend).changed() {
        brush.color = color.to_srgba_unmultiplied();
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
