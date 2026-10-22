use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Rect, Sense, Stroke, StrokeKind, Ui, pos2};

use super::axis::TimeAxis;
use super::theme;
use crate::keymap::{self, Action};
use crate::model::Note;
use crate::model::note_ops::LayerKind;
use crate::model::{Track, Uid};
use crate::session::Session;

pub const BAND_H: f32 = 13.0;
const EDGE: f32 = 5.0;

#[derive(Clone, Copy)]
enum Grab {
    Move(f64),
    Start,
    End,
}

pub fn color(kind: LayerKind) -> Color32 {
    match kind {
        LayerKind::Quantize => theme::solo(),
        LayerKind::Arpeggiate => theme::violet(),
        LayerKind::Legato => theme::live(),
    }
}

/// Which row each layer sits in, so overlapping layers are stacked, and how many rows that takes.
pub fn rows(track: &Track) -> (Vec<usize>, usize) {
    let mut ends: Vec<f64> = Vec::new();
    let mut order: Vec<usize> = (0..track.note_layers.len()).collect();
    order.sort_by(|a, b| track.note_layers[*a].start.total_cmp(&track.note_layers[*b].start));
    let mut row = vec![0; track.note_layers.len()];
    for k in order {
        let l = &track.note_layers[k];
        let free = ends.iter().position(|e| *e <= l.start + 1e-9);
        row[k] = free.unwrap_or(ends.len());
        match free {
            Some(r) => ends[r] = l.end,
            None => ends.push(l.end),
        }
    }
    (row, ends.len().max(1))
}

/// Draws a track's note layers along `band`, clipped to `visible`, and lets them be moved, resized,
/// switched off, applied to the notes and deleted.
pub fn band(ui: &mut Ui, band: Rect, visible: Rect, axis: &TimeAxis, track: &mut Track, session: &mut Session) {
    let bypass = keymap::active(ui, Action::SnapBypass);
    let snap = session.snap;
    let painter = ui.painter_at(visible);
    let grab_key = ui.id().with("note_layer_grab");
    let mut apply = None;
    let mut remove = None;
    let (rows, count) = rows(track);
    let row_h = band.height() / count as f32;
    for (k, row) in rows.into_iter().enumerate() {
        let layer = track.note_layers[k].clone();
        let top = band.top() + row as f32 * row_h;
        let full = Rect::from_x_y_ranges(axis.x(layer.start)..=axis.x(layer.end), top..=top + row_h - if count > 1 { 1.0 } else { 0.0 });
        let r = full.intersect(visible);
        if r.width() <= 0.0 || r.height() <= 0.0 {
            continue;
        }
        let id = ui.id().with(("note_layer", layer.id));
        let response = ui.interact(r, id, Sense::click_and_drag());
        let edge_at = |x: f32| if (x - full.left()).abs() <= EDGE { Some(Grab::Start) } else if (x - full.right()).abs() <= EDGE { Some(Grab::End) } else { None };
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let grab = edge_at(origin.x).unwrap_or(Grab::Move(axis.beat(origin.x) - layer.start));
            ui.data_mut(|d| d.insert_temp(grab_key, (layer.id, grab)));
        }
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((grabbed, grab)) = ui.data(|d| d.get_temp::<(Uid, Grab)>(grab_key))
            && grabbed == layer.id
        {
            let beat = axis.beat(pos.x);
            let min = snap.min_length();
            let l = &mut track.note_layers[k];
            match grab {
                Grab::Move(offset) => {
                    let length = l.end - l.start;
                    l.start = snap.apply(beat - offset, bypass).max(0.0);
                    l.end = l.start + length;
                }
                Grab::Start => l.start = snap.apply(beat, bypass).clamp(0.0, l.end - min),
                Grab::End => l.end = snap.apply(beat, bypass).max(l.start + min),
            }
            session.action_label = Some("Move Layer".into());
        }
        if response.drag_stopped() {
            ui.data_mut(|d| d.remove::<(Uid, Grab)>(grab_key));
        }
        if let Some(pos) = response.hover_pos() {
            match edge_at(pos.x) {
                Some(_) => ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal),
                None => ui.ctx().set_cursor_icon(if response.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab }),
            }
        }
        let color = color(layer.kind);
        let shade = if layer.enabled { 1.0 } else { 0.35 };
        painter.rect_filled(r, 0.0, color.gamma_multiply(0.75 * shade));
        painter.rect_stroke(r, 0.0, Stroke::new(1.0_f32, color.gamma_multiply(shade)), StrokeKind::Inside);
        let grid = crate::session::Snap::Grid(layer.grid).label();
        let text = match layer.kind {
            LayerKind::Legato => "Legato".to_string(),
            kind => format!("{} {grid}", kind.label()),
        };
        painter.with_clip_rect(r).text(pos2(r.left() + 4.0, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(9.0), theme::contrast_text(color));
        response
            .on_hover_text(format!("{} layer: changes how notes starting here play, without editing them", layer.kind.label()))
            .context_menu(|ui| {
                let l = &mut track.note_layers[k];
                if ui.checkbox(&mut l.enabled, "On").changed() {
                    session.action_label = Some("Toggle Layer".into());
                }
                if l.kind != LayerKind::Legato {
                    ui.menu_button("Grid", |ui| {
                        for (snap, label) in crate::session::Snap::OPTIONS.iter().skip(1) {
                            if let crate::session::Snap::Grid(g) = snap
                                && ui.selectable_label((l.grid - g).abs() < 1e-9, *label).clicked()
                            {
                                l.grid = *g;
                                session.action_label = Some("Layer Grid".into());
                                ui.close();
                            }
                        }
                    });
                }
                if ui.button("Apply to Notes").on_hover_text("Write the layer into the notes and remove it").clicked() {
                    apply = Some(k);
                    ui.close();
                }
                if ui.button("Delete Layer").clicked() {
                    remove = Some(k);
                    ui.close();
                }
            });
    }
    if let Some(k) = apply {
        crate::model::note_ops::bake_layer(track, k);
        session.action_label = Some("Apply Layer".into());
    }
    if let Some(k) = remove {
        track.note_layers.remove(k);
        session.action_label = Some("Delete Layer".into());
    }
}

/// Paints what a track's layers make of its notes: the notes they move, lengthen or add, faintly,
/// as they will play once every layer has had its turn.
pub fn paint_results(painter: &egui::Painter, grid: Rect, roll: &super::piano_roll::PianoRoll, notes: &[Note], color: Color32) {
    for note in notes {
        let r = roll.note_rect(grid, note);
        if !r.intersects(grid) {
            continue;
        }
        painter.rect_filled(r, 2.0, color.gamma_multiply(0.35));
        painter.rect_stroke(r, 2.0, Stroke::new(1.0_f32, theme::text().gamma_multiply(0.55)), StrokeKind::Inside);
    }
}
