use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Popup, Rect, RichText, Sense, Stroke, Ui, pos2};

use super::axis::TimeAxis;
use super::theme;
use crate::model::{Bars, NOTE_NAMES, Project, Scale, ScaleKind, Section};
use crate::session::Session;

pub const STRIP_H: f32 = 16.0;

pub fn scale_menu(ui: &mut Ui, scale: &mut Option<Scale>) -> bool {
    let before = *scale;
    let text = scale.map_or("No Scale".to_string(), |s| s.label());
    let color = if scale.is_some() { theme::text() } else { theme::text_dim() };
    ui.menu_button(RichText::new(text).color(color), |ui| {
        ui.set_min_width(180.0);
        let root = scale.map_or(0, |s| s.root);
        crate::ui::widgets::menu_heading(ui, "Key");
        egui::Grid::new("scale_roots").spacing(egui::vec2(0.0, 0.0)).show(ui, |ui| {
            for (i, name) in NOTE_NAMES.iter().enumerate() {
                let selected = scale.is_some_and(|s| s.root as usize == i);
                if crate::ui::widgets::menu_choice(ui, selected, RichText::new(*name).monospace().size(11.0)).clicked() {
                    let kind = scale.map_or(ScaleKind::Major, |s| s.kind);
                    *scale = Some(Scale { root: i as u8, kind });
                }
                if i % 6 == 5 {
                    ui.end_row();
                }
            }
        });
        if crate::ui::widgets::menu_choice(ui, scale.is_none(), "No Scale").clicked() {
            *scale = None;
            ui.close();
        }
        for kind in ScaleKind::ALL {
            let selected = scale.is_some_and(|s| s.kind == kind);
            if crate::ui::widgets::menu_choice(ui, selected, kind.label()).clicked() {
                *scale = Some(Scale { root, kind });
                ui.close();
            }
        }
    })
    .response
    .on_hover_text("Scale: piano roll highlighting and Key Filter devices");
    *scale != before
}

pub fn time_signature(ui: &mut Ui, meter: &mut Section) -> bool {
    ui.add(egui::DragValue::new(&mut meter.beats_per_bar).range(1..=16).suffix("/4")).on_hover_text("Time signature").changed()
}

/// The note values a section can swing.
pub fn swing_units() -> Vec<crate::model::division::Value> {
    crate::model::division::notes(4, 32)
}

/// How much the section swings, and which note value: every second one on the grid comes late as
/// it plays.
pub fn swing(ui: &mut Ui, meter: &mut Section) -> bool {
    let mut swing = meter.swing * 100.0;
    let units = swing_units();
    let unit = crate::model::division::label(meter.swing_unit, &units);
    let mut changed = ui
        .add(egui::DragValue::new(&mut swing).range(0.0..=100.0).speed(0.5).fixed_decimals(0).prefix("Swing ").suffix("%"))
        .on_hover_text(format!("Every second {unit} of everything on the grid comes late as it plays: notes, warped audio and video, drawings and automation. 100% is a triplet feel."))
        .changed();
    if changed {
        meter.swing = (swing / 100.0).clamp(0.0, 1.0);
    }
    egui::ComboBox::from_id_salt("swing_unit").selected_text(unit).width(44.0).show_ui(ui, |ui| {
        for v in &units {
            changed |= crate::ui::widgets::menu_value(ui, &mut meter.swing_unit, v.beats, v.name.as_str()).changed();
        }
    })
    .response
    .on_hover_text("The note value that swings");
    changed
}

pub fn meter_widgets(ui: &mut Ui, meter: &mut Section) -> bool {
    let mut changed = time_signature(ui, meter);
    changed |= swing(ui, meter);
    changed |= scale_menu(ui, &mut meter.scale);
    changed
}

pub fn edit_at(ui: &mut Ui, project: &mut Project, beat: f64) -> bool {
    let mut meter = project.meter_at(beat);
    let changed = meter_widgets(ui, &mut meter);
    if changed {
        project.set_meter_at(beat, meter);
    }
    changed
}

fn describe(m: &Section) -> String {
    let mut text = format!("{}/4", m.beats_per_bar);
    if let Some(s) = m.scale {
        text.push_str(&format!(" · {}", s.label()));
    }
    if m.swing > 0.0 {
        text.push_str(&format!(" · Swing {:.0}% {}", m.swing * 100.0, crate::model::division::label(m.swing_unit, &swing_units())));
    }
    text
}

#[derive(Default)]
pub struct Strip {
    drag: Option<f64>,
    menu: Option<(f64, f64)>,
}

impl Strip {
    pub fn show(&mut self, ui: &mut Ui, rect: Rect, axis: &TimeAxis, project: &mut Project, session: &mut Session, bypass: bool) {
        let response = ui.interact(rect, ui.id().with("sections"), Sense::click_and_drag());
        let meters = project.meters();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::panel_dark());
        let (view_a, view_b) = axis.visible(rect);
        for (i, m) in meters.iter().enumerate() {
            let end = meters.get(i + 1).map_or(view_b, |n| n.start);
            if end < view_a || m.start > view_b {
                continue;
            }
            let x0 = axis.x(m.start).max(rect.left() - 1.0);
            let x1 = axis.x(end).min(rect.right());
            let body = Rect::from_x_y_ranges(x0..=x1, rect.y_range());
            if i % 2 == 1 {
                painter.rect_filled(body, 0.0, Color32::from_white_alpha(6));
            }
            if m.start > 0.0 {
                let x = axis.x(m.start).round() + 0.5;
                painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.5_f32, theme::accent()));
            }
            let label_x = x0.max(rect.left()) + 5.0;
            let clip = ui.painter_at(Rect::from_x_y_ranges(label_x..=(x1 - 3.0).max(label_x), rect.y_range()));
            clip.text(pos2(label_x, rect.center().y), Align2::LEFT_CENTER, describe(m), FontId::proportional(10.0), theme::text_dim());
        }
        painter.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0_f32, theme::separator()));

        let marker_at = |x: f32| meters.iter().skip(1).find(|m| (axis.x(m.start) - x).abs() <= 5.0).map(|m| m.start);
        if let Some(pos) = response.hover_pos()
            && self.drag.is_none()
            && marker_at(pos.x).is_some()
        {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            self.drag = marker_at(origin.x);
        }
        if let (Some(from), Some(pos)) = (self.drag, response.interact_pointer_pos())
            && response.dragged()
        {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            let beat = axis.beat(pos.x).max(0.0);
            let others: Vec<Section> = meters.iter().filter(|m| m.start != from).copied().collect();
            let target = if bypass { beat.round() } else { Bars::new(&others).snap_to_bar(beat) };
            if target != from {
                let moved = project.move_section(from, target);
                if moved != from {
                    self.drag = Some(moved);
                    session.action_label = Some("Move Section".into());
                }
            }
        }
        if response.drag_stopped() {
            self.drag = None;
        }
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let beat = axis.beat(pos.x).max(0.0);
            self.menu = Some((project.meter_at(beat).start, beat));
        }
        if response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some(start) = project.add_section(axis.beat(pos.x).max(0.0))
        {
            self.menu = Some((start, start));
            session.action_label = Some("Add Section".into());
        }
        response.clone().on_hover_text("Sections: time signature, swing and scale · click to edit · double-click to add a change · drag a marker to move it");

        let Some((start, beat)) = self.menu else { return };
        Popup::menu(&response)
            .open_memory(response.clicked().then_some(egui::SetOpenCommand::Bool(true)))
            .at_pointer_fixed()
            .show(|ui| {
            let bars = project.bars();
            let label = if start > 0.0 { format!("From bar {}", bars.format_bar(start)) } else { "Song start".to_string() };
            crate::ui::widgets::menu_heading(ui, &label);
            crate::ui::widgets::popup_body(ui, |ui| {
                ui.horizontal(|ui| {
                    if edit_at(ui, project, start) {
                        session.action_label = Some("Edit Section".into());
                    }
                });
            });
            let at = bars.snap_to_bar(beat);
            if at > 0.0
                && meters.iter().all(|m| (m.start - at).abs() > 1e-6)
                && crate::ui::widgets::menu_item(ui, format!("Add change at bar {}", bars.format_bar(at))).clicked()
                && let Some(added) = project.add_section(at)
            {
                self.menu = Some((added, added));
                session.action_label = Some("Add Section".into());
            }
            if start > 0.0 && crate::ui::widgets::menu_item(ui, "Remove change").clicked() {
                project.remove_section(start);
                session.action_label = Some("Remove Section".into());
                self.menu = None;
                ui.close();
            }
        });
    }
}
