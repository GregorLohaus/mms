//! The takes of a comped clip, a row each under its editor: what each take holds, where the comp
//! picks it, and dragging across a take (or clicking it) to pick it there. The note editor and the
//! audio editor show the same lane, each drawing its takes' own content in it.

use eframe::egui::{self, Align2, Color32, FontId, Painter, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::axis::TimeAxis;
use super::theme;
use crate::model::{CompSegment, comp};
use crate::session::Snap;

/// How tall a take's row is, at most.
pub const TAKE_H: f32 = 18.0;
/// How wide the takes' names are, at the start of their rows.
pub const LABEL_W: f32 = 56.0;

/// How tall the lane is for `count` takes in an editor `height` tall.
pub fn height(count: usize, height: f32) -> f32 {
    if count == 0 { 0.0 } else { (count as f32 * TAKE_H + 2.0).min(height * 0.3) }
}

/// Draws one take's row: its rect, the take, and the ranges the comp picks it over.
pub type PaintTake<'a> = dyn Fn(&Painter, Rect, u32, &[(f64, f64)]) + 'a;

/// A takes lane, kept between frames: the take being dragged across, and where from.
#[derive(Default)]
pub struct TakesLane {
    swipe: Option<(u32, f64)>,
}

impl TakesLane {
    /// Shows the takes `rows` (by id, in order) in `rect`, `comp` saying where each plays; `paint`
    /// draws a take's content in its row, given where the comp picks it. `range` is what of the
    /// content can be picked, `axis` places the content's beats. Gives back the take to pick and
    /// from where to where, when one was picked.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        rows: &[u32],
        comp: &[CompSegment],
        color: Color32,
        snap: Snap,
        bypass: bool,
        range: (f64, f64),
        axis: &TimeAxis,
        paint: &PaintTake<'_>,
    ) -> Option<(u32, f64, f64)> {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::panel_dark());
        painter.line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0_f32, theme::separator()));
        let count = rows.len();
        if count == 0 {
            return None;
        }
        let row_h = ((rect.height() - 2.0) / count as f32).min(TAKE_H);
        let lanes = Rect::from_min_max(pos2(rect.left() + LABEL_W, rect.top() + 1.0), pos2(rect.right(), rect.top() + 1.0 + row_h * count as f32));
        let row = |i: usize| Rect::from_min_size(pos2(rect.left(), lanes.top() + i as f32 * row_h), vec2(rect.width(), row_h));
        let mut action: Option<(u32, f64, f64)> = None;

        for (i, &take) in rows.iter().enumerate() {
            let r = row(i);
            let lane = Rect::from_min_max(pos2(lanes.left(), r.top()), r.max);
            if i % 2 == 1 {
                painter.rect_filled(lane, 0.0, Color32::from_white_alpha(4));
            }
            let segments: Vec<(f64, f64)> = comp::ranges(comp, take).into_iter().map(|(a, b)| (a.max(range.0), b.min(range.1))).filter(|(a, b)| b > a).collect();
            let inside = painter.with_clip_rect(lane.intersect(painter.clip_rect()));
            for &(a, b) in &segments {
                let seg = Rect::from_min_max(pos2(axis.x_written(a).max(lane.left()), lane.top() + 1.0), pos2(axis.x_written(b).min(lane.right()), lane.bottom() - 1.0));
                if seg.width() > 0.0 {
                    inside.rect_filled(seg, 0.0, color.gamma_multiply(0.28));
                    inside.rect_stroke(seg, 0.0, Stroke::new(1.0_f32, color.gamma_multiply(0.8)), StrokeKind::Inside);
                }
            }
            paint(&inside, lane, take, &segments);
            let label = Rect::from_min_max(r.min, pos2(lanes.left(), r.bottom()));
            let used = !segments.is_empty();
            painter.rect_filled(label, 0.0, if used { color.gamma_multiply(0.22) } else { theme::panel() });
            let name = format!("Take {}", i + 1);
            painter.text(pos2(label.left() + 6.0, label.center().y), Align2::LEFT_CENTER, &name, FontId::proportional(10.0), if used { theme::text() } else { theme::text_dim() });
            let response = ui.interact(label, ui.id().with(("take_label", take)), Sense::click());
            super::widgets::name_area(&response, &name);
            if response.on_hover_text("Use this whole take").clicked() {
                action = Some((take, range.0, range.1));
            }
        }

        let response = ui.interact(lanes, ui.id().with("take_lanes"), Sense::click_and_drag());
        super::widgets::name_area(&response, "Takes");
        let take_under = |y: f32| -> Option<u32> {
            let i = ((y - lanes.top()) / row_h).floor();
            (i >= 0.0).then(|| rows.get(i as usize).copied()).flatten()
        };
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && let Some(take) = take_under(origin.y)
        {
            self.swipe = Some((take, snap.apply(axis.written(origin.x), bypass)));
        }
        if let Some((take, from)) = self.swipe
            && let Some(pos) = response.interact_pointer_pos().or(response.hover_pos())
        {
            let to = snap.apply(axis.written(pos.x), bypass);
            let (a, b) = (from.min(to).max(range.0), from.max(to).min(range.1));
            if let Some(i) = rows.iter().position(|t| *t == take) {
                let r = row(i);
                let preview = Rect::from_min_max(pos2(axis.x_written(a), r.top()), pos2(axis.x_written(b), r.bottom()));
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
            let beat = axis.written(pos.x);
            let (a, b) = match comp.iter().find(|c| beat >= c.start && beat < c.end) {
                Some(c) => (c.start, c.end),
                None => {
                    let g = match snap {
                        Snap::Grid(g) => g,
                        Snap::Off => 1.0,
                    };
                    ((beat / g).floor() * g, (beat / g).floor() * g + g)
                }
            };
            action = Some((take, a.max(range.0), b.min(range.1)));
        }
        response.on_hover_text("Drag across a take to comp that range from it · click to swap the segment");
        action.filter(|(_, a, b)| b > a)
    }
}
