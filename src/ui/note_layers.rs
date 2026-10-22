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

/// The selected time range, when it covers this track: applying a layer writes only that part.
pub fn time_range(session: &Session, track: Uid) -> Option<(f64, f64)> {
    let selection = &session.selection;
    selection.time.filter(|_| selection.time_tracks.is_empty() || selection.time_tracks.contains(&track)).map(|t| (t.start.min(t.end), t.start.max(t.end)))
}

/// Draws a track's note layers along `band`, clipped to `visible`, and lets them be moved, resized,
/// switched off and deleted. A click opens the layer's settings. Returns the layer the user asked to
/// apply to the notes, which the caller does with `note_ops::bake_layer`.
pub fn band(ui: &mut Ui, band: Rect, visible: Rect, axis: &TimeAxis, track: &mut Track, session: &mut Session) -> Option<usize> {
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
        let mut text = match layer.kind {
            LayerKind::Legato => "Legato".to_string(),
            kind => format!("{} {grid}", kind.label()),
        };
        let summary = layer.settings.summary(layer.kind);
        if !summary.is_empty() {
            text = format!("{text} · {summary}");
        }
        painter.with_clip_rect(r).text(pos2(r.left() + 4.0, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(9.0), theme::contrast_text(color));
        let response = response.on_hover_text(format!("{} layer: changes how notes starting here play, without editing them. Click for its settings.", layer.kind.label()));
        let within = time_range(session, track.id);
        let mut menu = |ui: &mut Ui| {
            if let Some(action) = settings(ui, &mut track.note_layers[k], session, within) {
                match action {
                    Request::Apply => apply = Some(k),
                    Request::Delete => remove = Some(k),
                }
                ui.close();
            }
        };
        egui::Popup::menu(&response).id(id.with("settings")).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(&mut menu);
        response.context_menu(&mut menu);
    }
    if let Some(k) = remove {
        track.note_layers.remove(k);
        session.action_label = Some("Delete Layer".into());
    }
    apply
}

/// Writes layer `k` of the track into its notes, inside the selected time range when there is one.
pub fn apply(project: &mut crate::model::Project, track: Uid, k: usize, session: &mut Session) {
    let spare = project.new_id();
    let within = time_range(session, track);
    if let Some(t) = project.track_mut(track)
        && crate::model::note_ops::bake_layer(t, k, within, spare)
    {
        session.action_label = Some("Apply Layer".into());
    }
}

enum Request {
    Apply,
    Delete,
}

fn grid_menu(ui: &mut Ui, label: &str, grid: &mut f64, session: &mut Session) {
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(label).selected_text(crate::session::Snap::Grid(*grid).label()).show_ui(ui, |ui| {
            for (snap, name) in crate::session::Snap::OPTIONS.iter().skip(1) {
                if let crate::session::Snap::Grid(g) = snap
                    && ui.selectable_label((*grid - g).abs() < 1e-9, *name).clicked()
                {
                    *grid = *g;
                    session.action_label = Some("Layer Settings".into());
                }
            }
        });
    });
}

fn percent(ui: &mut Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, session: &mut Session) {
    let slider = egui::Slider::new(value, range).text(label).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|t| t.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0));
    if ui.add(slider).changed() {
        session.action_label = Some("Layer Settings".into());
    }
}

/// A layer's settings, the ones its kind uses, and the actions on it.
fn settings(ui: &mut Ui, layer: &mut crate::model::note_ops::NoteLayer, session: &mut Session, within: Option<(f64, f64)>) -> Option<Request> {
    use crate::model::note_ops::{Direction, beats};
    ui.set_min_width(220.0);
    ui.label(egui::RichText::new(format!("{} Layer", layer.kind.label())).strong().color(color(layer.kind)));
    if ui.checkbox(&mut layer.enabled, "On").changed() {
        session.action_label = Some("Toggle Layer".into());
    }
    let s = &mut layer.settings;
    match layer.kind {
        LayerKind::Quantize => {
            grid_menu(ui, "Grid", &mut layer.grid, session);
            percent(ui, "Strength", &mut s.strength, 0.0..=1.0, session);
            percent(ui, "Swing", &mut s.swing, 0.0..=1.0, session);
            if ui.checkbox(&mut s.ends, "Quantize note ends").changed() {
                session.action_label = Some("Layer Settings".into());
            }
        }
        LayerKind::Arpeggiate => {
            grid_menu(ui, "Rate", &mut layer.grid, session);
            ui.horizontal_wrapped(|ui| {
                for d in Direction::ALL {
                    if ui.selectable_label(s.direction == d, d.label()).clicked() && s.direction != d {
                        s.direction = d;
                        session.action_label = Some("Layer Settings".into());
                    }
                }
            });
            if ui.add(egui::Slider::new(&mut s.octaves, 1..=4).text("Octaves")).changed() {
                session.action_label = Some("Layer Settings".into());
            }
            percent(ui, "Gate", &mut s.gate, 0.05..=1.0, session);
        }
        LayerKind::Legato => {
            let slider = egui::Slider::new(&mut s.gap, -0.25..=0.25).step_by(1.0 / 64.0).text("Gap").custom_formatter(|v, _| match v {
                v if v > 1e-9 => format!("{} gap", beats(v)),
                v if v < -1e-9 => format!("{} overlap", beats(-v)),
                _ => "none".into(),
            });
            if ui.add(slider).on_hover_text("Space left before the next note; to the left the notes overlap it").changed() {
                session.action_label = Some("Layer Settings".into());
            }
        }
    }
    ui.separator();
    let inside = within.filter(|(a, b)| *a < layer.end && *b > layer.start);
    let label = if inside.is_some() { "Apply to Notes in Time Selection" } else { "Apply to Notes" };
    let hint = if inside.is_some() { "Write the layer into the notes inside the selected time range; the rest of the layer stays" } else { "Write the layer into the notes and remove it" };
    if ui.button(label).on_hover_text(hint).clicked() {
        return Some(Request::Apply);
    }
    if ui.button("Delete Layer").clicked() {
        return Some(Request::Delete);
    }
    None
}

/// Paints what a track's layers make of its notes: the notes they move, lengthen or add, faintly,
/// as they will play once every layer has had its turn.
pub fn paint_results(painter: &egui::Painter, grid: Rect, roll: &super::piano_roll::PianoRoll, notes: &[(Note, Color32)]) {
    for (note, color) in notes {
        let r = roll.note_rect(grid, note);
        if !r.intersects(grid) {
            continue;
        }
        painter.rect_filled(r, 2.0, color.gamma_multiply(0.45));
        painter.rect_stroke(r, 2.0, Stroke::new(1.0_f32, *color), StrokeKind::Inside);
    }
}
