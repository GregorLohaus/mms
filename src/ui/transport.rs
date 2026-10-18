use eframe::egui::{self, RichText, Ui};

use super::{axis, theme};
use crate::history::History;
use crate::model::Project;
use crate::session::{MainView, Session, Snap};

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session, history: &mut History) {
    ui.horizontal_centered(|ui| {
        ui.label(RichText::new("mms").strong().size(15.0).color(theme::ACCENT));
        ui.add_space(8.0);
        for (view, label) in [(MainView::Arrange, "ARRANGE"), (MainView::Mix, "MIX")] {
            let selected = session.main_view == view;
            if ui
                .selectable_label(selected, RichText::new(label).size(11.0).strong())
                .clicked()
            {
                session.main_view = view;
            }
        }
        ui.separator();

        if ui.add_enabled(history.can_undo(), egui::Button::new("⟲")).on_hover_text("Undo (Ctrl+Z)").clicked() {
            history.undo(project);
            session.selection.prune(project);
        }
        if ui.add_enabled(history.can_redo(), egui::Button::new("⟳")).on_hover_text("Redo (Ctrl+Shift+Z)").clicked() {
            history.redo(project);
            session.selection.prune(project);
        }
        ui.separator();

        let t = &mut session.transport;
        if ui.button("⏹").on_hover_text("Stop").clicked() {
            t.stop();
        }
        let play = if t.playing { "⏸" } else { "▶" };
        if ui
            .add(egui::Button::new(RichText::new(play).color(if t.playing { theme::ACCENT } else { theme::TEXT })))
            .on_hover_text("Play (Space)")
            .clicked()
        {
            t.toggle();
        }
        ui.toggle_value(&mut t.looping, "🔁").on_hover_text("Loop");
        ui.toggle_value(&mut t.follow, "⏭").on_hover_text("Follow playhead");
        ui.separator();

        ui.label(
            RichText::new(axis::format_position(t.playhead, project.beats_per_bar))
                .monospace()
                .size(14.0)
                .color(theme::TEXT),
        );
        ui.label(
            RichText::new(axis::format_time(project.beats_to_seconds(t.playhead)))
                .monospace()
                .size(12.0)
                .color(theme::TEXT_DIM),
        );
        ui.separator();

        ui.add(
            egui::DragValue::new(&mut project.tempo)
                .range(20.0..=400.0)
                .speed(0.2)
                .fixed_decimals(2)
                .suffix(" bpm"),
        );
        ui.add(
            egui::DragValue::new(&mut project.beats_per_bar)
                .range(1..=16)
                .suffix("/4"),
        );
        ui.separator();

        ui.label(RichText::new("Grid").color(theme::TEXT_DIM));
        egui::ComboBox::from_id_salt("snap")
            .selected_text(session.snap.label())
            .width(64.0)
            .show_ui(ui, |ui| {
                for (snap, label) in Snap::OPTIONS {
                    ui.selectable_value(&mut session.snap, snap, label);
                }
            });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.toggle_value(&mut session.show_detail, "Detail").on_hover_text("Bottom panel");
            ui.toggle_value(&mut session.show_inspector, "Inspector");
        });
    });
}
