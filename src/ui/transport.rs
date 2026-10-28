use eframe::egui::{self, RichText, Ui};

use super::{axis, theme};
use crate::audio::AudioEngine;
use crate::history::History;
use crate::model::Project;
use crate::session::{FileAction, Grid, Session, Tool};
use crate::keymap::{self, Action};

/// The parts of the top bar, each of which can be left out in Settings. Settings itself stays.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarItem {
    Logo,
    File,
    Projects,
    Layouts,
    Panels,
    Undo,
    Transport,
    Loop,
    Follow,
    Metronome,
    Recording,
    Midi,
    Keyboard,
    Position,
    Clock,
    Tempo,
    TimeSignature,
    Swing,
    Scale,
    Grid,
    Tools,
    Engine,
}

impl BarItem {
    pub const ALL: [BarItem; 22] = [
        BarItem::Logo,
        BarItem::File,
        BarItem::Projects,
        BarItem::Layouts,
        BarItem::Panels,
        BarItem::Undo,
        BarItem::Transport,
        BarItem::Loop,
        BarItem::Follow,
        BarItem::Metronome,
        BarItem::Recording,
        BarItem::Midi,
        BarItem::Keyboard,
        BarItem::Position,
        BarItem::Clock,
        BarItem::Tempo,
        BarItem::TimeSignature,
        BarItem::Swing,
        BarItem::Scale,
        BarItem::Grid,
        BarItem::Tools,
        BarItem::Engine,
    ];

    pub fn key(self) -> &'static str {
        match self {
            BarItem::Logo => "logo",
            BarItem::File => "file",
            BarItem::Projects => "projects",
            BarItem::Layouts => "layouts",
            BarItem::Panels => "panels",
            BarItem::Undo => "undo",
            BarItem::Transport => "transport",
            BarItem::Loop => "loop",
            BarItem::Follow => "follow",
            BarItem::Metronome => "metronome",
            BarItem::Recording => "recording",
            BarItem::Midi => "midi",
            BarItem::Keyboard => "keyboard",
            BarItem::Position => "position",
            BarItem::Clock => "clock",
            BarItem::Tempo => "tempo",
            BarItem::TimeSignature => "time-signature",
            BarItem::Swing => "swing",
            BarItem::Scale => "scale",
            BarItem::Grid => "grid",
            BarItem::Tools => "tools",
            BarItem::Engine => "engine",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BarItem::Logo => "Name",
            BarItem::File => "File menu",
            BarItem::Projects => "Project tabs",
            BarItem::Layouts => "Layout tabs",
            BarItem::Panels => "Panels menu",
            BarItem::Undo => "Undo and redo",
            BarItem::Transport => "Stop, play, record",
            BarItem::Loop => "Loop",
            BarItem::Follow => "Follow playhead",
            BarItem::Metronome => "Metronome",
            BarItem::Recording => "Recording options",
            BarItem::Midi => "MIDI activity",
            BarItem::Keyboard => "Keyboard MIDI",
            BarItem::Position => "Position",
            BarItem::Clock => "Time",
            BarItem::Tempo => "Tempo",
            BarItem::TimeSignature => "Time signature",
            BarItem::Swing => "Swing",
            BarItem::Scale => "Scale",
            BarItem::Grid => "Grid",
            BarItem::Tools => "Tools",
            BarItem::Engine => "Audio engine",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|i| i.key() == key)
    }

    /// Whether the bar shows it, from the settings.
    pub fn shown(self, settings: &crate::config::Settings) -> bool {
        !settings.hidden_bar_items.iter().any(|k| k == self.key())
    }

    /// Show or hide it, saved in the settings.
    pub fn set_shown(self, shown: bool) {
        let mut settings = crate::config::settings();
        settings.hidden_bar_items.retain(|k| k != self.key());
        if !shown {
            settings.hidden_bar_items.push(self.key().into());
        }
        crate::config::set_settings(settings);
    }
}

pub fn show(
    ui: &mut Ui,
    project: &mut Project,
    session: &mut Session,
    history: &mut History,
    audio: &AudioEngine,
) {
    // The status and Settings on the right are laid out first; the rest gets the width left over,
    // and scrolls sideways (with the wheel too) when the window is narrower than it.
    let shown = crate::config::settings();
    let full = ui.available_rect_before_wrap();
    let width_key = egui::Id::new("transport_left_width");
    let left_width: f32 = ui.data(|d| d.get_temp(width_key)).unwrap_or(0.0);
    let room = full.width() - left_width > 240.0;
    let right = ui.scope_builder(egui::UiBuilder::new().max_rect(full).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| status(ui, session, audio, room, &shown)).response.rect;
    let left = egui::Rect::from_min_max(full.min, egui::pos2((right.left() - 1.0).max(full.left()), full.bottom()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(left).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
        if ui.rect_contains_pointer(left) {
            ui.input_mut(|i| {
                if i.smooth_scroll_delta.x == 0.0 {
                    i.smooth_scroll_delta = egui::vec2(i.smooth_scroll_delta.y, 0.0);
                }
            });
        }
        egui::ScrollArea::horizontal()
            .id_salt("transport_bar")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_height(left.height());
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    controls(ui, project, session, history, &shown);
                    let used = ui.min_rect().width();
                    ui.data_mut(|d| d.insert_temp(width_key, used));
                });
            });
    });
    ui.advance_cursor_after_rect(full);
}

/// A bar button with an icon or a short word at the transport bar's size.
fn icon(ui: &mut Ui, selected: bool, text: impl Into<RichText>) -> egui::Response {
    super::widgets::bar_button(ui, selected, text.into().size(12.0))
}

/// Everything in the transport bar left of the status: the file menu and layouts, undo, the
/// transport, the time and tempo, the grid and the tools.
fn controls(ui: &mut Ui, project: &mut Project, session: &mut Session, history: &mut History, settings: &crate::config::Settings) {
    use super::widgets::bar;
    let on = |item: BarItem| item.shown(settings);
    // Sections meet with no gap, so where one ends and the next begins there is one divider.
    ui.spacing_mut().item_spacing.x = 0.0;
    if on(BarItem::Logo) {
        ui.add_space(10.0);
        ui.label(RichText::new("mms").strong().size(15.0).color(theme::accent()));
        ui.add_space(10.0);
    }
    bar(ui, |ui| {
        if !on(BarItem::File) {
            return;
        }
        let file = icon(ui, false, "File");
        egui::Popup::menu(&file).show(|ui| {
            for (action, label, shortcut) in [
                (FileAction::New, "New Project", Action::New),
                (FileAction::Open, "Open…", Action::Open),
                (FileAction::Save, "Save", Action::Save),
                (FileAction::SaveAs, "Save As…", Action::SaveAs),
                (FileAction::Close, "Close Project", Action::CloseProject),
                (FileAction::Quit, "Quit", Action::Quit),
            ] {
                // Render sits just above Quit.
                if action == FileAction::Quit && crate::ui::widgets::menu_item_shortcut(ui, "Render…", &keymap::text(Action::Render)).clicked() {
                    session.show_render = true;
                }
                if crate::ui::widgets::menu_item_shortcut(ui, label, &keymap::text(shortcut)).clicked() {
                    session.file_request = Some(action);
                }
            }
        });
    });
    if on(BarItem::Projects) {
        bar(ui, |ui| project_tabs(ui, session));
    }
    bar(ui, |ui| {
        if on(BarItem::Layouts) {
            layout_tabs(ui, session);
        }
        if on(BarItem::Panels) {
            panels_menu(ui, session);
        }
    });
    bar(ui, |ui| {
        if !on(BarItem::Undo) {
            return;
        }
        ui.add_enabled_ui(history.can_undo(), |ui| {
            if icon(ui, false, "⟲").on_hover_text(keymap::label(Action::Undo)).clicked() {
                history.undo(project, &mut session.selection);
                session.selection.prune(project);
            }
        });
        ui.add_enabled_ui(history.can_redo(), |ui| {
            if icon(ui, false, "⟳").on_hover_text(keymap::label(Action::Redo)).clicked() {
                history.redo(project, &mut session.selection);
                session.selection.prune(project);
            }
        });
    });
    bar(ui, |ui| {
        let t = &mut session.transport;
        if on(BarItem::Transport) {
            if icon(ui, false, "⏹").on_hover_text("Stop").clicked() {
                t.stop();
            }
            let play = RichText::new(if t.playing { "⏸" } else { "▶" }).color(if t.playing { theme::accent() } else { theme::text() });
            if icon(ui, t.playing, play).on_hover_text(keymap::label(Action::Play)).clicked() {
                t.toggle_from_cue();
            }
            let pulse = t.counting && (ui.input(|i| i.time) * 4.0).fract() < 0.5;
            let record_color = if t.recording && !pulse { theme::arm() } else if t.recording { theme::arm().gamma_multiply(0.4) } else { theme::text_dim() };
            if icon(ui, t.recording, RichText::new("⏺").color(record_color)).on_hover_text(format!("Record MIDI into the selected track ({})", keymap::text(Action::Record))).clicked() {
                t.toggle_record();
            }
        }
        if t.counting {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
        }
        if on(BarItem::Loop) && icon(ui, t.looping, "🔁").on_hover_text("Loop").clicked() {
            t.looping = !t.looping;
        }
        if on(BarItem::Follow) && icon(ui, t.follow, "⏭").on_hover_text("Follow playhead").clicked() {
            t.follow = !t.follow;
        }
        if on(BarItem::Metronome) && icon(ui, project.settings.metronome, "Click").on_hover_text("Metronome").clicked() {
            project.settings.metronome = !project.settings.metronome;
        }
        if !on(BarItem::Recording) {
            return;
        }
        let comp = icon(ui, false, if project.settings.comping { "Comp" } else { "Overdub" }).on_hover_text("Recording options");
        egui::Popup::menu(&comp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            let settings = &mut project.settings;
            crate::ui::widgets::menu_heading(ui, "Loop recording");
            crate::ui::widgets::menu_value(ui, &mut settings.comping, true, "Comp: one take per loop pass");
            crate::ui::widgets::menu_value(ui, &mut settings.comping, false, "Overdub: merge passes into the clip");
            crate::ui::widgets::menu_heading(ui, "Count-in");
            for (bars, label) in [(0, "Off"), (1, "1 bar"), (2, "2 bars")] {
                crate::ui::widgets::menu_value(ui, &mut settings.count_in, bars, label);
            }
            if crate::ui::widgets::menu_choice(ui, settings.input_quantize, "Quantize recorded notes to the grid").clicked() {
                settings.input_quantize = !settings.input_quantize;
            }
        });
    });
    let lit = session.midi_activity.1.is_some_and(|at| at.elapsed().as_secs_f32() < 0.15);
    if session.midi_activity.1.is_some_and(|at| at.elapsed().as_secs_f32() < 0.3) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    }
    if on(BarItem::Midi) {
        ui.add_space(8.0);
        ui.label(RichText::new("MIDI").size(10.0).color(if lit { theme::live() } else { theme::text_dim().gamma_multiply(0.6) })).on_hover_text("MIDI input activity");
        ui.add_space(8.0);
    }

    if on(BarItem::Keyboard) {
        bar(ui, |ui| {
            let keys = &mut session.keys;
            let text = if keys.on { format!("Keys {} · {}", crate::ui::piano_roll::note_name(keys.base), keys.velocity) } else { "Keys".into() };
            let hint = format!("{}\n\n{} turns it on and off", crate::keyboard_midi::KeyboardMidi::help(), keymap::text(Action::KeyboardMidi));
            if icon(ui, keys.on, text).on_hover_text(hint).clicked() {
                keys.on = !keys.on;
            }
        });
    }

    let playhead = session.transport.playhead;
    if on(BarItem::Position) || on(BarItem::Clock) {
        bar(ui, |ui| {
            ui.add_space(10.0);
            if on(BarItem::Position) {
                ui.label(RichText::new(project.bars().format_position(playhead)).monospace().size(14.0).color(theme::text()));
                ui.add_space(6.0);
            }
            if on(BarItem::Clock) {
                ui.label(RichText::new(axis::format_time(project.beats_to_seconds(playhead))).monospace().size(12.0).color(theme::text_dim()));
            }
            ui.add_space(10.0);
        });
    }
    // The tempo, the section at the playhead and the grid, drawn as bar buttons are.
    let mut meter = project.meter_at(playhead);
    let sectioned = project.sections.iter().any(|s| s.start > 0.0);
    let mut changed = false;
    super::widgets::bar_fields(ui, |ui| {
        use super::widgets::bar_cell;
        if on(BarItem::Tempo) {
            bar_cell(ui, |ui| ui.add(egui::DragValue::new(&mut project.tempo).range(20.0..=400.0).speed(0.2).fixed_decimals(2).suffix(" bpm")));
        }
        if on(BarItem::TimeSignature) {
            changed |= bar_cell(ui, |ui| super::sections::time_signature(ui, &mut meter));
        }
        if on(BarItem::Swing) {
            changed |= bar_cell(ui, |ui| super::sections::swing(ui, &mut meter));
        }
        if on(BarItem::Scale) {
            changed |= bar_cell(ui, |ui| super::sections::scale_menu(ui, &mut meter.scale));
        }
        if sectioned && (on(BarItem::TimeSignature) || on(BarItem::Swing) || on(BarItem::Scale)) {
            bar_cell(ui, |ui| ui.label(RichText::new("§").color(theme::accent())).on_hover_text("Time signature, swing and scale show the section at the playhead"));
        }
        if !on(BarItem::Grid) {
            return;
        }
        bar_cell(ui, |ui| {
            egui::ComboBox::from_id_salt("snap").selected_text(format!("Grid {}", session.grid.label())).width(76.0).show_ui(ui, |ui| {
                crate::ui::widgets::menu_value(ui, &mut session.grid, Grid::Off, "Off");
                let auto = matches!(session.grid, Grid::Auto(_));
                if crate::ui::widgets::menu_choice(ui, auto, "Auto").on_hover_text("The grid follows the zoom in each view; finer and coarser make its lines denser or sparser").clicked() && !auto {
                    session.grid = match session.last_grid {
                        Grid::Auto(d) => Grid::Auto(d),
                        _ => Grid::Auto(0),
                    };
                }
                ui.separator();
                // Off or automatic, the size it last had is picked from: any choice fixes it.
                let mut beats = match (session.grid, session.last_grid) {
                    (Grid::Fixed(g), _) | (_, Grid::Fixed(g)) => g,
                    _ => 1.0,
                };
                if crate::ui::widgets::division_menu(ui, &mut beats, &Grid::values(), matches!(session.grid, Grid::Fixed(_))) {
                    session.grid = Grid::Fixed(beats);
                }
            })
        });
    });
    if changed {
        project.set_meter_at(playhead, meter);
        if sectioned {
            session.action_label = Some("Edit Section".into());
        }
    }
    if !on(BarItem::Tools) {
        return;
    }
    bar(ui, |ui| {
        let shortcuts = [Action::ToolSelect, Action::ToolTime, Action::ToolPen, Action::ToolErase, Action::ToolSlice];
        for ((tool, label), shortcut) in Tool::ALL.into_iter().zip(shortcuts) {
            if icon(ui, session.tool == tool, label).on_hover_text(format!("{label} tool ({})", keymap::text(shortcut))).clicked() {
                session.tool = tool;
            }
        }
    });
}

/// The right end of the transport bar: Settings, the latest status message, and the audio engine,
/// whose text gives way to just its dot when there is no `room`.
fn status(ui: &mut Ui, session: &mut Session, audio: &AudioEngine, room: bool, settings: &crate::config::Settings) {
    ui.spacing_mut().item_spacing.x = 0.0;
    if icon(ui, session.show_settings, "Settings").on_hover_text("Settings shared by every project").clicked() {
        session.show_settings = !session.show_settings;
    }
    if !BarItem::Engine.shown(settings) {
        return status_message(ui, session);
    }
    let (dot, text) = match &audio.status {
        Some(status) => (
            if audio.error.is_some() || audio.xruns() > 0 { theme::mute() } else { theme::live() },
            format!("{} · {} kHz · {:.0}%", status.host, status.sample_rate as f32 / 1000.0, audio.load() * 100.0),
        ),
        None => (theme::arm(), "No audio".to_string()),
    };
    let label = RichText::new(if room { format!("⏺ {text}") } else { "⏺".into() }).size(11.0).color(dot);
    if super::widgets::bar_button(ui, session.show_audio_settings, label)
        .on_hover_text(audio.error.clone().unwrap_or_else(|| if room { "Audio settings".into() } else { text.clone() }))
        .clicked()
    {
        session.show_audio_settings = !session.show_audio_settings;
    }
    status_message(ui, session);
}

/// The latest status message, for a few seconds.
fn status_message(ui: &mut Ui, session: &mut Session) {
    if let Some((message, at)) = &session.status {
        if at.elapsed().as_secs_f32() < 5.0 {
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(message).size(11.0).color(theme::text_dim())).truncate());
            ui.add_space(12.0);
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        } else {
            session.status = None;
        }
    }
}

/// The open projects, one tab each: click to bring one to the front, middle-click or right-click
/// to close it. A dot marks unsaved changes.
fn project_tabs(ui: &mut Ui, session: &mut Session) {
    use crate::session::ProjectRequest;
    for (i, tab) in session.projects.iter().enumerate() {
        let front = i == session.front_project;
        let text = RichText::new(if tab.dirty { format!("{} •", tab.name) } else { tab.name.clone() }).size(11.5);
        let response = icon(ui, front, text).on_hover_text(tab.path.as_ref().map_or("Not saved yet".into(), |p| p.display().to_string()));
        if response.clicked() {
            session.project_request = Some(ProjectRequest::Show(i));
        }
        if response.middle_clicked() {
            session.project_request = Some(ProjectRequest::Close(i));
        }
        response.context_menu(|ui| {
            if crate::ui::widgets::menu_item_shortcut(ui, "Close", &keymap::text(Action::CloseProject)).clicked() {
                session.project_request = Some(ProjectRequest::Close(i));
            }
        });
    }
    if icon(ui, false, "+").on_hover_text(format!("New project ({})", keymap::text(Action::New))).clicked() {
        session.file_request = Some(FileAction::New);
    }
}

/// The layout tabs: click to switch, double- or right-click to rename, duplicate or delete, + to
/// add one.
fn layout_tabs(ui: &mut Ui, session: &mut Session) {
    let layouts = &mut session.layouts;
    let mut remove = None;
    for i in 0..layouts.list.len() {
        let renaming = ui.data(|d| d.get_temp::<usize>(egui::Id::new("layout_rename"))) == Some(i);
        if renaming {
            let edit = ui.add(egui::TextEdit::singleline(&mut layouts.list[i].name).desired_width(80.0).font(egui::FontId::proportional(11.0)));
            if !edit.has_focus() && !edit.gained_focus() {
                edit.request_focus();
            }
            if edit.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                ui.data_mut(|d| d.remove::<usize>(egui::Id::new("layout_rename")));
                if layouts.list[i].name.trim().is_empty() {
                    layouts.list[i].name = format!("Layout {}", i + 1);
                }
            }
            continue;
        }
        let response = icon(ui, layouts.current == i, RichText::new(layouts.list[i].name.to_uppercase()).size(11.0).strong());
        if response.clicked() {
            layouts.current = i;
        }
        if response.double_clicked() {
            ui.data_mut(|d| d.insert_temp(egui::Id::new("layout_rename"), i));
        }
        response.context_menu(|ui| {
            if crate::ui::widgets::menu_item(ui, "Rename").clicked() {
                ui.data_mut(|d| d.insert_temp(egui::Id::new("layout_rename"), i));
                ui.close();
            }
            if crate::ui::widgets::menu_item(ui, "Duplicate").clicked() {
                layouts.current = i;
                layouts.duplicate(None);
                ui.close();
            }
            if ui.add_enabled_ui(layouts.list.len() > 1, |ui| crate::ui::widgets::menu_item(ui, "Delete")).inner.clicked() {
                remove = Some(i);
                ui.close();
            }
        });
    }
    if let Some(i) = remove {
        layouts.remove(i);
    }
    if icon(ui, false, "+").on_hover_text("New layout from this one").clicked() {
        layouts.duplicate(Some("Layout".into()));
        ui.data_mut(|d| d.insert_temp(egui::Id::new("layout_rename"), session.layouts.current));
    }
}

/// The Panels menu: where each panel goes, and the tabbed panels.
fn panels_menu(ui: &mut Ui, session: &mut Session) {
    use crate::ui::layout;
    let mut request = None;
    // A popup that only a click outside closes, so it stays open while panels are placed and edited.
    let button = icon(ui, false, "Panels").on_hover_text("Choose where each panel goes, and make tabbed panels");
    egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(480.0);
        ui.spacing_mut().item_spacing.y = 10.0;
        request = layout::menu(ui, session.layouts.current(), &session.tabbed_panels);
        layout::tabbed_editor(ui, session);
    });
    if let Some(request) = request {
        let at = ui.ctx().content_rect().center() - egui::vec2(300.0, 200.0);
        apply_layout_request(session, request, at);
    }
}

/// Carries out a layout request: places a panel, or takes it out.
pub fn apply_layout_request(session: &mut Session, request: crate::ui::layout::Request, at: egui::Pos2) {
    use crate::ui::layout::Request;
    match request {
        Request::Place(panel, dock) => session.layouts.current_mut().place(panel, dock, at),
        Request::Hide(panel) => session.layouts.current_mut().remove(&panel),
    }
}
