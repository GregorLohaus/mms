use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Stroke, Ui, pos2, vec2};

use super::{theme, widgets};
use crate::history::History;
use crate::session::Session;

const ROW_H: f32 = theme::ROW_H;
const LANE_W: f32 = 12.0;

pub fn show(ui: &mut Ui, session: &mut Session, history: &History) {
    let entries = history.entries();
    let cursor = history.cursor();
    widgets::form(ui, |form| {
        form.line(|ui| {
            let title = RichText::new(format!("HISTORY · {} steps", entries.len())).size(10.5).color(theme::text_dim());
            widgets::line_with_buttons(ui, title, |ui| {
                if ui.add_enabled_ui(history.can_redo(), |ui| widgets::segment(ui, false, "Redo")).inner.clicked() {
                    session.history_jump = history.redo_target();
                }
                if ui.add_enabled_ui(history.can_undo(), |ui| widgets::segment(ui, false, "Undo")).inner.clicked() {
                    session.history_jump = history.parent_of(cursor);
                }
            });
        });
    });
    ui.add_space(-1.0);

    let count = entries.len() + 1;
    let parent = |p: usize| history.parent_of(p).unwrap_or(0);
    let mut lane = vec![0usize; count];
    let mut first_child = vec![usize::MAX; count];
    let mut lanes = 1;
    for p in 1..count {
        let up = parent(p);
        if first_child[up] == usize::MAX {
            first_child[up] = p;
            lane[p] = lane[up];
        } else {
            lane[p] = lanes;
            lanes += 1;
        }
    }
    let mut on_path = vec![false; count];
    let mut at = cursor;
    loop {
        on_path[at] = true;
        match history.parent_of(at) {
            Some(up) => at = up,
            None => break,
        }
    }
    let mut ahead = vec![false; count];
    let mut probe = cursor;
    let mut guard = 0;
    while let Some(next) = next_redo(history, probe, &first_child) {
        ahead[next] = true;
        probe = next;
        guard += 1;
        if guard > count {
            break;
        }
    }
    let tone = |p: usize| {
        if on_path[p] {
            theme::accent()
        } else if ahead[p] {
            theme::text_dim()
        } else {
            theme::text_dim().gamma_multiply(0.45)
        }
    };
    let graph_w = lanes.min(8) as f32 * LANE_W + 6.0;
    let lane_x = |left: f32, l: usize| left + 8.0 + l.min(7) as f32 * LANE_W;

    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical()
        .id_salt("history_panel")
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show_rows(ui, ROW_H, count, |ui, range| {
            for row in range {
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                let painter = ui.painter_at(rect);
                painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::separator()));
                if row == cursor {
                    painter.rect_filled(rect, 0.0, theme::accent().gamma_multiply(0.18));
                } else if response.hovered() {
                    painter.rect_filled(rect, 0.0, theme::row_selected());
                }
                let mid = rect.center().y;
                for child in 1..count {
                    let from = parent(child);
                    if row < from || row > child {
                        continue;
                    }
                    let x = lane_x(rect.left(), lane[child]);
                    let stroke = Stroke::new(1.5_f32, tone(child));
                    if row == from {
                        if lane[child] != lane[from] {
                            painter.line_segment([pos2(lane_x(rect.left(), lane[from]), mid), pos2(x, rect.bottom())], stroke);
                        } else {
                            painter.line_segment([pos2(x, mid), pos2(x, rect.bottom())], stroke);
                        }
                    } else if row == child {
                        painter.line_segment([pos2(x, rect.top()), pos2(x, mid)], stroke);
                    } else {
                        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], stroke);
                    }
                }
                let dot = pos2(lane_x(rect.left(), lane[row]), mid);
                if row == cursor {
                    painter.circle_filled(dot, 4.5, theme::accent());
                    painter.circle_stroke(dot, 6.5, Stroke::new(1.0_f32, theme::accent().gamma_multiply(0.6)));
                } else {
                    painter.circle_filled(dot, 3.0, tone(row));
                }
                let (label, detail) = match row {
                    0 => ("Empty Project".to_string(), String::new()),
                    n => {
                        let e = &entries[n - 1];
                        let secs = (e.time / 1000) % 86400;
                        (e.label.clone(), format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60))
                    }
                };
                let color = if on_path[row] { theme::text() } else if ahead[row] { theme::text_dim() } else { theme::text_dim().gamma_multiply(0.6) };
                let text_left = rect.left() + graph_w + 8.0;
                let clip = painter.with_clip_rect(egui::Rect::from_min_max(pos2(text_left, rect.top()), pos2(rect.right() - 60.0, rect.bottom())));
                clip.text(pos2(text_left, mid), Align2::LEFT_CENTER, label, FontId::proportional(12.0), color);
                painter.text(pos2(rect.right() - 6.0, mid), Align2::RIGHT_CENTER, detail, FontId::proportional(10.0), Color32::from_gray(110));
                if response.clicked() {
                    session.history_jump = Some(row);
                }
            }
        });
}

fn next_redo(history: &History, at: usize, first_child: &[usize]) -> Option<usize> {
    if at == history.cursor() {
        return history.redo_target();
    }
    (first_child.get(at).copied().filter(|c| *c != usize::MAX)).and_then(|_| {
        (at + 1..=history.entries().len()).rev().find(|p| history.parent_of(*p) == Some(at))
    })
}
