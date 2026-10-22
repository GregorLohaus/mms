use eframe::egui::{self, RichText, Ui};

use super::{axis, theme};
use crate::audio::AudioEngine;
use crate::history::History;
use crate::model::Project;
use crate::session::{FileAction, MainView, Session, Snap, Tool};
use crate::keymap::{self, Action};

pub fn show(
    ui: &mut Ui,
    project: &mut Project,
    session: &mut Session,
    history: &mut History,
    audio: &AudioEngine,
) {
    ui.horizontal_centered(|ui| {
        ui.label(RichText::new("mms").strong().size(15.0).color(theme::accent()));
        ui.menu_button("File", |ui| {
            for (action, label, shortcut) in [
                (FileAction::New, "New Project", Action::New),
                (FileAction::Open, "Open…", Action::Open),
                (FileAction::Save, "Save", Action::Save),
                (FileAction::SaveAs, "Save As…", Action::SaveAs),
                (FileAction::Quit, "Quit", Action::Quit),
            ] {
                if action == FileAction::Quit {
                    ui.separator();
                    if ui.add(egui::Button::new("Render…").shortcut_text(keymap::text(Action::Render))).clicked() {
                        session.show_render = true;
                        ui.close();
                    }
                    ui.separator();
                }
                if ui.add(egui::Button::new(label).shortcut_text(keymap::text(shortcut))).clicked() {
                    session.file_request = Some(action);
                    ui.close();
                }
            }
        });
        ui.add_space(4.0);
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

        if ui.add_enabled(history.can_undo(), egui::Button::new("⟲")).on_hover_text(keymap::label(Action::Undo)).clicked() {
            history.undo(project, &mut session.selection);
            session.selection.prune(project);
        }
        if ui.add_enabled(history.can_redo(), egui::Button::new("⟳")).on_hover_text(keymap::label(Action::Redo)).clicked() {
            history.redo(project, &mut session.selection);
            session.selection.prune(project);
        }
        ui.separator();

        let from_cue = session.tool == Tool::Time;
        let t = &mut session.transport;
        if ui.button("⏹").on_hover_text("Stop").clicked() {
            t.stop();
        }
        let play = if t.playing { "⏸" } else { "▶" };
        if ui
            .add(egui::Button::new(RichText::new(play).color(if t.playing { theme::accent() } else { theme::text() })))
            .on_hover_text(keymap::label(Action::Play))
            .clicked()
        {
            t.toggle_from_cue(from_cue);
        }
        let pulse = t.counting && (ui.input(|i| i.time) * 4.0).fract() < 0.5;
        let record_color = if t.recording && !pulse { theme::arm() } else if t.recording { theme::arm().gamma_multiply(0.4) } else { theme::text_dim() };
        if ui
            .add(egui::Button::new(RichText::new("⏺").color(record_color)).selected(t.recording))
            .on_hover_text(format!("Record MIDI into the selected track ({})", keymap::text(Action::Record)))
            .clicked()
        {
            t.toggle_record();
        }
        if t.counting {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
        }
        ui.toggle_value(&mut t.looping, "🔁").on_hover_text("Loop");
        ui.toggle_value(&mut t.follow, "⏭").on_hover_text("Follow playhead");
        ui.toggle_value(&mut project.settings.metronome, RichText::new("Click").size(11.0)).on_hover_text("Metronome");
        let mode = if project.settings.comping { "Comp" } else { "Overdub" };
        ui.menu_button(RichText::new(mode).size(11.0), |ui| {
            let settings = &mut project.settings;
            ui.label(RichText::new("Loop recording").size(11.0).color(theme::text_dim()));
            ui.radio_value(&mut settings.comping, true, "Comp: one take per loop pass");
            ui.radio_value(&mut settings.comping, false, "Overdub: merge passes into the clip");
            ui.separator();
            ui.label(RichText::new("Count-in").size(11.0).color(theme::text_dim()));
            ui.horizontal(|ui| {
                for (bars, label) in [(0, "Off"), (1, "1 bar"), (2, "2 bars")] {
                    ui.selectable_value(&mut settings.count_in, bars, label);
                }
            });
            ui.separator();
            ui.checkbox(&mut settings.input_quantize, "Quantize recorded notes to the grid");
        })
        .response
        .on_hover_text("Recording options");
        let lit = session.midi_activity.1.is_some_and(|at| at.elapsed().as_secs_f32() < 0.15);
        if session.midi_activity.1.is_some_and(|at| at.elapsed().as_secs_f32() < 0.3) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        }
        ui.label(RichText::new("MIDI").size(10.0).color(if lit { theme::live() } else { theme::text_dim().gamma_multiply(0.6) }))
            .on_hover_text("MIDI input activity");
        ui.separator();

        let t = &mut session.transport;
        ui.label(
            RichText::new(project.bars().format_position(t.playhead))
                .monospace()
                .size(14.0)
                .color(theme::text()),
        );
        ui.label(
            RichText::new(axis::format_time(project.beats_to_seconds(t.playhead)))
                .monospace()
                .size(12.0)
                .color(theme::text_dim()),
        );
        ui.separator();

        ui.add(
            egui::DragValue::new(&mut project.tempo)
                .range(20.0..=400.0)
                .speed(0.2)
                .fixed_decimals(2)
                .suffix(" bpm"),
        );
        let playhead = session.transport.playhead;
        let sectioned = project.sections.iter().any(|s| s.start > 0.0);
        let changed = super::sections::edit_at(ui, project, playhead);
        if changed && sectioned {
            session.action_label = Some("Edit Section".into());
        }
        if sectioned {
            ui.label(RichText::new("§").size(11.0).color(theme::accent()))
                .on_hover_text("Time signature, swing and scale show the section at the playhead");
        }
        ui.separator();

        ui.label(RichText::new("Grid").color(theme::text_dim()));
        egui::ComboBox::from_id_salt("snap")
            .selected_text(session.snap.label())
            .width(64.0)
            .show_ui(ui, |ui| {
                for (snap, label) in Snap::OPTIONS {
                    ui.selectable_value(&mut session.snap, snap, label);
                }
            });

        ui.separator();
        let shortcuts = [Action::ToolSelect, Action::ToolTime, Action::ToolPen, Action::ToolErase, Action::ToolSlice];
        for ((tool, label), shortcut) in Tool::ALL.into_iter().zip(shortcuts) {
            let selected = session.tool == tool;
            if ui
                .selectable_label(selected, RichText::new(label).size(11.0))
                .on_hover_text(format!("{label} tool ({})", keymap::text(shortcut)))
                .clicked()
            {
                session.tool = tool;
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.toggle_value(&mut session.show_settings, "Settings").on_hover_text("Project settings");
            ui.toggle_value(&mut session.show_utilities, "Utilities").on_hover_text("Preview, file browser and history");
            ui.toggle_value(&mut session.show_detail, "Detail").on_hover_text("Bottom panel");
            ui.toggle_value(&mut session.show_inspector, "Inspector");
            if let Some((message, at)) = &session.status {
                if at.elapsed().as_secs_f32() < 5.0 {
                    ui.add(egui::Label::new(RichText::new(message).size(11.0).color(theme::text_dim())).truncate());
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                } else {
                    session.status = None;
                }
            }
            ui.separator();
            let (dot, text) = match &audio.status {
                Some(status) => (
                    if audio.error.is_some() || audio.xruns() > 0 { theme::mute() } else { theme::live() },
                    format!("{} · {} kHz · {:.0}%", status.host, status.sample_rate as f32 / 1000.0, audio.load() * 100.0),
                ),
                None => (theme::arm(), "No audio".to_string()),
            };
            let label = RichText::new(format!("⏺ {text}")).size(11.0).color(dot);
            if ui
                .selectable_label(session.show_audio_settings, label)
                .on_hover_text(audio.error.clone().unwrap_or_else(|| "Audio settings".into()))
                .clicked()
            {
                session.show_audio_settings = !session.show_audio_settings;
            }
        });
    });
}

