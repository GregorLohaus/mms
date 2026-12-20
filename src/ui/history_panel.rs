use eframe::egui::{Sense, Stroke, Ui, pos2};

use super::{people, theme, widgets};
use crate::history::{History, Row};
use crate::session::Session;

const LANE_W: f32 = 12.0;

/// The steps taken in the project, with those others took in a shared one among them: theirs are
/// dim, marked with who took them, and aren't gone to.
pub fn show(ui: &mut Ui, session: &mut Session, history: &History) {
    let entries = history.entries();
    let theirs = history.theirs();
    let rows = history.rows();
    let cursor = history.cursor();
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
    // Where each of one's own is among all, and the lane of the own one before each of all.
    let mut shown = vec![0usize; count];
    let mut lane_of_row = Vec::with_capacity(rows.len());
    for (r, row) in rows.iter().enumerate() {
        if let Row::Mine(p) = *row {
            shown[p] = r;
        }
        lane_of_row.push(match *row {
            Row::Mine(p) => lane[p],
            Row::Theirs(_) => lane_of_row.last().copied().unwrap_or(0),
        });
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

    widgets::table(ui, |table| {
        let steps = entries.len();
        let mut count_text = format!("{steps} step{}", if steps == 1 { "" } else { "s" });
        if !theirs.is_empty() {
            count_text += &format!(" · {} by others", theirs.len());
        }
        table.title_with("History", &count_text, |ui| {
            if ui.add_enabled_ui(history.can_redo(), |ui| widgets::segment(ui, false, "Redo")).inner.clicked() {
                session.history_jump = history.redo_target();
            }
            if ui.add_enabled_ui(history.can_undo(), |ui| widgets::segment(ui, false, "Undo")).inner.clicked() {
                session.history_jump = history.undo_target();
            }
        });
        widgets::List::new("history_panel").follows_end().rows(table, rows.len(), |table, row| {
            let time = |ms: u64| {
                let secs = (ms / 1000) % 86400;
                format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
            };
            let response = match rows[row] {
                Row::Mine(0) => widgets::ListRow::new("Empty Project").selected(cursor == 0).dim(!on_path[0]).indent(graph_w).show(table),
                Row::Mine(p) => {
                    let e = &entries[p - 1];
                    // The graph of steps is drawn over the room left before the label.
                    widgets::ListRow::new(&e.label).selected(p == cursor).dim(!on_path[p]).detail(time(e.time)).indent(graph_w).show(table)
                }
                Row::Theirs(k) => {
                    let t = &theirs[k];
                    let row = widgets::ListRow::new(&t.label).dim(true).by(&t.by, people::color(t.seat)).detail(time(t.time)).indent(graph_w).sense(Sense::hover());
                    row.show(table).on_hover_text(format!("{}'s step: only they can take it back", t.by))
                }
            };
            let rect = response.rect;
            let painter = table.ui().painter_at(rect);
            let mid = rect.center().y;
            for child in 1..count {
                let (from, to) = (shown[parent(child)], shown[child]);
                if row < from || row > to {
                    continue;
                }
                let x = lane_x(rect.left(), lane[child]);
                let stroke = Stroke::new(1.5_f32, tone(child));
                if row == from {
                    if lane[child] != lane_of_row[from] {
                        painter.line_segment([pos2(lane_x(rect.left(), lane_of_row[from]), mid), pos2(x, rect.bottom())], stroke);
                    } else {
                        painter.line_segment([pos2(x, mid), pos2(x, rect.bottom())], stroke);
                    }
                } else if row == to {
                    painter.line_segment([pos2(x, rect.top()), pos2(x, mid)], stroke);
                } else {
                    painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], stroke);
                }
            }
            let dot = pos2(lane_x(rect.left(), lane_of_row[row]), mid);
            match rows[row] {
                Row::Mine(p) if p == cursor => {
                    painter.circle_filled(dot, 4.5, theme::accent());
                    painter.circle_stroke(dot, 6.5, Stroke::new(1.0_f32, theme::accent().gamma_multiply(0.6)));
                }
                Row::Mine(p) => {
                    painter.circle_filled(dot, 3.0, tone(p));
                    if response.clicked() {
                        session.history_jump = Some(p);
                    }
                }
                Row::Theirs(k) => {
                    painter.circle_filled(dot, 2.5, theme::panel());
                    painter.circle_stroke(dot, 2.5, Stroke::new(1.5_f32, people::color(theirs[k].seat)));
                }
            }
        });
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
