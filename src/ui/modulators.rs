//! A device's modulators, in a column at its card's end: each a cycle drawn with automation's
//! points, a length to repeat at, and a Map button; on an instrument that plays each note apart, a
//! note's pressure, timbre or pitch instead of a cycle. While one maps, clicking a parameter of the
//! track maps or unmaps it; Alt-dragging a parameter sets how far and which way a modulator moves it.

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Rect, ScrollArea, Sense, Stroke, Ui, pos2, vec2};

use super::axis::{SongTime, TimeAxis};
use super::{theme, widgets};
use crate::keymap::{self, Action};
use crate::model::{MAP_AMOUNT, ModSource, Modulator, Param, ParamTarget, Track, Uid, mod_length_label, mod_lengths};
use crate::session::{Session, Snap};

/// The column's width, beside the card's own.
pub const COLUMN_W: f32 = 232.0;
const EDIT_H: f32 = 60.0;

/// Each modulator's colour, by its place on its device.
pub fn color(index: usize) -> Color32 {
    const COLORS: [Color32; 6] = [
        Color32::from_rgb(94, 196, 182),
        Color32::from_rgb(233, 120, 160),
        Color32::from_rgb(146, 200, 92),
        Color32::from_rgb(240, 170, 80),
        Color32::from_rgb(120, 150, 240),
        Color32::from_rgb(200, 130, 230),
    ];
    COLORS[index % COLORS.len()]
}

/// How far each modulator moves `target`, in its colour.
pub fn ranges(track: &Track, target: ParamTarget) -> Vec<(f32, Color32)> {
    track
        .devices
        .iter()
        .flat_map(|d| d.modulators.iter().enumerate())
        .filter_map(|(i, m)| Some((m.amount(target)?, color(i))))
        .collect()
}

/// The modulator mapping parameters, when it is on this track: its device's place and its own.
fn mapping(track: &Track, session: &Session) -> Option<(usize, usize)> {
    let (device, m) = session.mapping?;
    let d = track.devices.iter().position(|d| d.id == device)?;
    (m < track.devices[d].modulators.len()).then_some((d, m))
}

/// Whether clicks and drags on the track's parameters go to modulation rather than their values.
pub fn takes_over(ui: &Ui, track: &Track, session: &Session) -> bool {
    mapping(track, session).is_some() || keymap::active(ui, Action::Modulate)
}

/// The modulator an Alt-drag on `target` sets: the one used last if it moves it, else the last
/// one that does, else the one used last (which the drag maps).
fn amount_owner(track: &Track, target: ParamTarget, session: &Session) -> Option<(usize, usize)> {
    let focused = session.modulator.and_then(|(device, m)| {
        let d = track.devices.iter().position(|d| d.id == device)?;
        (m < track.devices[d].modulators.len()).then_some((d, m))
    });
    let moves = |(d, m): (usize, usize)| track.devices[d].modulators[m].amount(target).is_some();
    let mapped = track
        .devices
        .iter()
        .enumerate()
        .flat_map(|(d, dev)| (0..dev.modulators.len()).map(move |m| (d, m)))
        .rfind(|&dm| moves(dm));
    focused.filter(|&dm| moves(dm)).or(mapped).or(focused)
}

/// Map clicks and Alt-drags on a parameter's control. `pixels` is how far a drag goes for the
/// whole range. Says whether anything changed.
pub fn interact(ui: &Ui, response: &egui::Response, track: &mut Track, target: ParamTarget, session: &mut Session, pixels: f32) -> bool {
    if !track.automatable(target) {
        return false;
    }
    if let Some((d, m)) = mapping(track, session) {
        let mapped = track.devices[d].modulators[m].amount(target).is_some();
        let painter = ui.painter();
        let tint = color(m);
        if mapped {
            painter.rect_filled(response.rect, 0.0, tint.gamma_multiply(0.18));
        }
        painter.rect_stroke(response.rect, 0.0, Stroke::new(if response.hovered() { 2.0_f32 } else { 1.0 }, tint), egui::StrokeKind::Inside);
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if response.clicked() {
            let modulator = &mut track.devices[d].modulators[m];
            if mapped {
                modulator.unmap(target);
                session.action_label = Some("Unmap Modulator".into());
            } else {
                modulator.set_amount(target, MAP_AMOUNT);
                session.action_label = Some("Map Modulator".into());
            }
            return true;
        }
        return false;
    }
    if !keymap::active(ui, Action::Modulate) {
        return false;
    }
    let Some((d, m)) = amount_owner(track, target, session) else { return false };
    let device = track.devices[d].id;
    let amount = track.devices[d].modulators[m].amount(target);
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
        let text = format!("Mod {} · {}", m + 1, amount.map_or("not mapped".into(), |a| format!("{:+.0}%", a * 100.0)));
        let at = response.rect.right_top() + vec2(4.0, 0.0);
        ui.ctx()
            .layer_painter(egui::LayerId::new(egui::Order::Tooltip, response.id.with("mod_amount")))
            .text(at, Align2::LEFT_TOP, text, FontId::proportional(10.5), color(m));
    }
    if response.dragged() {
        let delta = response.drag_delta();
        let fine = if keymap::active(ui, Action::Fine) { 0.1 } else { 1.0 };
        let next = (amount.unwrap_or(0.0) + (delta.x - delta.y) * fine / pixels).clamp(-1.0, 1.0);
        if Some(next) != amount {
            track.devices[d].modulators[m].set_amount(target, next);
            session.modulator = Some((device, m));
            session.action_label = Some("Modulation Amount".into());
            return true;
        }
    }
    false
}

/// How tall the column of `count` modulators is: its heading, and each one's row and cycle, sharing
/// their lines.
pub fn natural_height(count: usize) -> f32 {
    theme::ROW_H + count as f32 * (theme::ROW_H + EDIT_H - 2.0)
}

/// The modulators of the track's device at `index`, in `rect`. Says whether any changed.
pub fn column(ui: &mut Ui, rect: Rect, track: &mut Track, index: usize, session: &mut Session, time: &SongTime, beats_per_bar: u32) -> bool {
    let device = track.devices[index].id;
    let mut changed = false;
    let mut remove = None;
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
    ui.spacing_mut().item_spacing.y = 0.0;
    widgets::name(&ui, ui.clip_rect(), &format!("Modulators of {}", track.devices[index].name));
    let mut folded = false;
    widgets::fold_heading_row(&mut ui, &format!("Modulators · {}", track.devices[index].modulators.len()), &mut folded, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::segment(ui, false, "+").on_hover_text("Add a modulator").clicked() {
                add(track, index, session, beats_per_bar);
                changed = true;
            }
        });
    });
    if folded {
        track.devices[index].modulators_folded = true;
    }
    widgets::join_above(&mut ui);
    ScrollArea::vertical().id_salt(("modulators", device)).auto_shrink([false, false]).show(&mut ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();
        for m in 0..track.devices[index].modulators.len() {
            let tint = color(m);
            let length = track.devices[index].modulators[m].length;
            let source = track.devices[index].modulators[m].source;
            let note_by_note = track.devices[index].takes_expression();
            let mapping = session.mapping == Some((device, m));
            let targets = track.devices[index].modulators[m].targets.len();
            widgets::table(ui, |table| {
                // Named in its colour, which marks the parameters it moves.
                table.title_in(&format!("Mod {}", m + 1), "", tint, |ui| {
                    if widgets::segment(ui, false, "×").on_hover_text("Remove the modulator").clicked() {
                        remove = Some(m);
                    }
                    let map = format!("Map{}", if targets > 0 { format!(" · {targets}") } else { String::new() });
                    if widgets::segment_in(ui, mapping, map, tint)
                        .on_hover_text("Click parameters of the track to map or unmap them; Alt-drag a parameter to set how far it moves")
                        .clicked()
                    {
                        session.mapping = if mapping { None } else { Some((device, m)) };
                        session.modulator = Some((device, m));
                    }
                });
                // What moves it, and for a cycle how long it is, sharing a line.
                table.line(|ui| {
                    let half = (ui.available_width() / 2.0).round();
                    let width = if source == ModSource::Cycle { half } else { ui.available_width() };
                    ui.allocate_ui(vec2(width, theme::ROW_H), |ui| {
                        let mut picked = source;
                        if widgets::Dropdown::new(("mod_source", device, m))
                            .show_value(ui, &mut picked, ModSource::ALL.map(|s| (s, s.label())))
                            .on_hover_text("What moves it: its cycle, or the notes' pressure, timbre or pitch bend (MPE)")
                            .changed()
                        {
                            track.devices[index].modulators[m].source = picked;
                            session.modulator = Some((device, m));
                            session.action_label = Some("Modulator Source".into());
                            changed = true;
                        }
                    });
                    if source == ModSource::Cycle {
                        widgets::Dropdown::new(("mod_length", device, m))
                            .show(ui, mod_length_label(length, beats_per_bar), |ui| {
                                let mut beats = length;
                                if widgets::division_menu(ui, &mut beats, &mod_lengths(beats_per_bar), true) {
                                    track.devices[index].modulators[m].set_length(beats);
                                    session.modulator = Some((device, m));
                                    session.action_label = Some("Modulator Length".into());
                                    changed = true;
                                }
                            })
                            .on_hover_text("How long a cycle is; it repeats from the song's start");
                    }
                });
            });
            widgets::join_above(ui);
            let (edit, _) = ui.allocate_exact_size(vec2(width, EDIT_H), Sense::hover());
            if source == ModSource::Cycle {
                changed |= cycle_editor(ui, edit, &mut track.devices[index].modulators[m], (device, m), session, time);
            } else {
                let (what, how) = match source {
                    ModSource::Pressure => ("pressure", "from none to its whole amount"),
                    ModSource::Timbre => ("timbre (slide)", "either way from its middle"),
                    _ => ("pitch bend", "its whole amount an octave up or down"),
                };
                let what = if note_by_note {
                    format!("Each note's {what} moves what this maps {how}: this device's own for that note alone, the rest by the latest note's")
                } else {
                    format!("The latest note's {what} on the track moves what this maps, {how}")
                };
                ui.painter().rect_filled(edit, 0.0, theme::bg());
                let galley = ui.painter().layout(what, FontId::proportional(10.5), theme::text_dim(), edit.width() - 16.0);
                ui.painter().galley(edit.left_top() + vec2(8.0, (edit.height() - galley.size().y) / 2.0), galley, theme::text_dim());
            }
            widgets::outline(ui.painter(), edit);
            widgets::join_above(ui);
        }
    });
    if let Some(m) = remove {
        track.devices[index].modulators.remove(m);
        for slot in [&mut session.mapping, &mut session.modulator] {
            *slot = match *slot {
                Some((d, i)) if d == device && i == m => None,
                Some((d, i)) if d == device && i > m => Some((d, i - 1)),
                other => other,
            };
        }
        session.action_label = Some("Remove Modulator".into());
        changed = true;
    }
    changed
}

/// Adds a modulator a bar long to the track's device at `index`, and starts it mapping.
pub fn add(track: &mut Track, index: usize, session: &mut Session, beats_per_bar: u32) {
    let device = &mut track.devices[index];
    let m = device.add_modulator(Modulator::new(beats_per_bar as f64));
    session.mapping = Some((device.id, m));
    session.modulator = Some((device.id, m));
    session.action_label = Some("Add Modulator".into());
}

/// One cycle of a modulator, edited as automation is, with where the song is in it.
fn cycle_editor(ui: &mut Ui, rect: Rect, modulator: &mut Modulator, (device, m): (Uid, usize), session: &mut Session, time: &SongTime) -> bool {
    let length = modulator.length;
    // Edge to edge: the cycle's start and end are the cell's own lines.
    let mut axis = TimeAxis::at(rect.left(), 0.0, (rect.width() / length as f32).max(1e-3));
    // The cycle repeats from the song's start, its points written on the song's grid.
    axis.swing(time.swing.clone());
    // A grid finer than the cycle, so a short one still takes a shape.
    let snap = match session.grid.snap(axis.px_per_beat) {
        Snap::Off => Snap::Off,
        Snap::Grid(grid) => Snap::Grid(grid.min(length / 8.0)),
    };
    // Its middle line halfway up.
    let shape = Param::new("Modulation", 0.0, 100.0, 50.0, "%");
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    let id = ui.id().with(("modulator", device, m));
    let response = super::automation::lane_editor(&mut child, rect, id, &mut modulator.points, &shape, &axis, snap, color(m), &time.bars, true, true);
    for p in &mut modulator.points {
        p.beat = p.beat.clamp(0.0, length);
    }
    if response.is_pointer_button_down_on() {
        session.modulator = Some((device, m));
    }
    // Modulators are read where the playhead is written.
    let playhead = time.swing.written(session.transport.playhead);
    let x = axis.x_written(modulator.phase(playhead) * length);
    let painter = ui.painter_at(rect);
    painter.vline(x, rect.y_range(), Stroke::new(1.0_f32, theme::playhead()));
    let y = rect.bottom() - 4.0 - modulator.value_at(playhead) * (rect.height() - 8.0);
    painter.circle_filled(pos2(x, y), 3.0, theme::playhead());
    if response.changed() {
        session.action_label = Some("Edit Modulator".into());
        return true;
    }
    false
}
