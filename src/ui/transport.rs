use eframe::egui::{self, RichText, Ui};

use super::{axis, theme, widgets};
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
    Multiplayer,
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
    pub const ALL: [BarItem; 23] = [
        BarItem::Logo,
        BarItem::File,
        BarItem::Projects,
        BarItem::Multiplayer,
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
            BarItem::Multiplayer => "multiplayer",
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
            BarItem::Multiplayer => "Shared project",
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
        crate::config::edit_settings(|s| {
            s.hidden_bar_items.retain(|k| k != self.key());
            if !shown {
                s.hidden_bar_items.push(self.key().into());
            }
        });
    }
}

/// How tall the top bar is.
pub const HEIGHT: f32 = 36.0;

pub fn show(
    ui: &mut Ui,
    title_bar: &super::title_bar::TitleBar,
    project: &mut Project,
    session: &mut Session,
    history: &mut History,
    audio: &AudioEngine,
) {
    let shown = crate::config::settings();
    let rect = title_bar.show(ui);
    widgets::bar(ui, "transport", rect, |ui| {
        let width_key = egui::Id::new("transport_left_width");
        let left_width: f32 = ui.data(|d| d.get_temp(width_key)).unwrap_or(0.0);
        let room = rect.width() - left_width > 240.0;
        widgets::at_end(ui, |ui| status(ui, session, audio, room, &shown));
        let controls = widgets::scrolled(ui, "controls", |ui| controls(ui, project, session, history, &shown));
        ui.data_mut(|d| d.insert_temp(width_key, controls.content_size.x));
    });
}

/// Everything in the transport bar left of the status: the file menu and layouts, undo, the
/// transport, the time and tempo, the grid and the tools.
fn controls(ui: &mut Ui, project: &mut Project, session: &mut Session, history: &mut History, settings: &crate::config::Settings) {
    let on = |item: BarItem| item.shown(settings);
    if on(BarItem::Logo) {
        widgets::sign_cell(ui, RichText::new("mms").strong().size(15.0).color(theme::accent()));
    }
    if on(BarItem::File) {
        file_menu(ui, session);
    }
    if on(BarItem::Projects) {
        project_tabs(ui, session);
    }
    if on(BarItem::Multiplayer) {
        super::multiplayer::bar_item(ui, session);
    }
    if on(BarItem::Layouts) {
        layout_tabs(ui, session);
    }
    if on(BarItem::Panels) {
        panels_menu(ui, session);
    }
    if on(BarItem::Undo) {
        ui.add_enabled_ui(history.can_undo(), |ui| {
            if widgets::segment(ui, false, "⟲").on_hover_text(keymap::label(Action::Undo)).clicked() {
                history.undo(project, &mut session.selection);
                session.selection.prune(project);
            }
        });
        ui.add_enabled_ui(history.can_redo(), |ui| {
            if widgets::segment(ui, false, "⟳").on_hover_text(keymap::label(Action::Redo)).clicked() {
                history.redo(project, &mut session.selection);
                session.selection.prune(project);
            }
        });
    }
    let t = &mut session.transport;
    if on(BarItem::Transport) {
        if widgets::segment(ui, false, "⏹").on_hover_text("Stop").clicked() {
            t.stop();
        }
        let (play, color) = if t.playing { ("⏸", theme::accent()) } else { ("▶", theme::text()) };
        if widgets::status_segment(ui, t.playing, play, color).on_hover_text(keymap::label(Action::Play)).clicked() {
            t.toggle_from_cue();
        }
        let pulse = t.counting && (ui.input(|i| i.time) * 4.0).fract() < 0.5;
        let color = if t.recording && !pulse { theme::arm() } else if t.recording { theme::arm().gamma_multiply(0.4) } else { theme::text_dim() };
        if widgets::status_segment(ui, t.recording, "⏺", color).on_hover_text(format!("Record MIDI into the selected track ({})", keymap::text(Action::Record))).clicked() {
            t.toggle_record();
        }
    }
    if t.counting {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
    }
    if on(BarItem::Loop) && widgets::segment(ui, t.looping, "🔁").on_hover_text("Loop").clicked() {
        t.looping = !t.looping;
    }
    if on(BarItem::Follow) && widgets::segment(ui, t.follow, "⏭").on_hover_text("Follow playhead").clicked() {
        t.follow = !t.follow;
    }
    if on(BarItem::Metronome) && widgets::segment(ui, project.settings.metronome, "Click").on_hover_text("Metronome").clicked() {
        project.settings.metronome = !project.settings.metronome;
    }
    if on(BarItem::Recording) {
        recording_menu(ui, project);
    }
    let midi = session.midi_activity.1.map(|at| at.elapsed().as_secs_f32());
    if midi.is_some_and(|ago| ago < 0.3) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    }
    if on(BarItem::Midi) {
        let color = if midi.is_some_and(|ago| ago < 0.15) { theme::live() } else { theme::text_dim().gamma_multiply(0.6) };
        widgets::sign_cell(ui, RichText::new("MIDI").size(10.0).color(color)).on_hover_text("MIDI input activity");
    }
    if on(BarItem::Keyboard) {
        let keys = &mut session.keys;
        let text = if keys.on { format!("Keys {} · {}", crate::ui::piano_roll::note_name(keys.base), keys.velocity) } else { "Keys".into() };
        let hint = format!("{}\n\n{} turns it on and off", crate::keyboard_midi::KeyboardMidi::help(), keymap::text(Action::KeyboardMidi));
        if widgets::segment(ui, keys.on, text).on_hover_text(hint).clicked() {
            keys.on = !keys.on;
        }
    }
    let playhead = session.transport.playhead;
    if on(BarItem::Position) {
        widgets::sign_cell(ui, RichText::new(project.bars().format_position(playhead)).monospace().size(14.0));
    }
    if on(BarItem::Clock) {
        widgets::sign_cell(ui, RichText::new(axis::format_time(project.beats_to_seconds(playhead))).monospace().color(theme::text_dim()));
    }
    if on(BarItem::Tempo) {
        widgets::number_cell(ui, egui::DragValue::new(&mut project.tempo).range(20.0..=400.0).speed(0.2).fixed_decimals(2).suffix(" bpm"));
    }
    // Of the section at the playhead.
    let mut meter = project.meter_at(playhead);
    let sectioned = project.sections.iter().any(|s| s.start > 0.0);
    let mut changed = false;
    if on(BarItem::TimeSignature) {
        changed |= super::sections::time_signature(ui, &mut meter);
    }
    if on(BarItem::Swing) {
        changed |= super::sections::swing(ui, &mut meter, "Swing ");
    }
    if on(BarItem::Scale) {
        changed |= super::sections::scale_menu(ui, &mut meter.scale);
    }
    if sectioned && (on(BarItem::TimeSignature) || on(BarItem::Swing) || on(BarItem::Scale)) {
        widgets::sign_cell(ui, RichText::new("§").color(theme::accent())).on_hover_text("Time signature, swing and scale show the section at the playhead");
    }
    if changed {
        project.set_meter_at(playhead, meter);
        if sectioned {
            session.action_label = Some("Edit Section".into());
        }
    }
    if on(BarItem::Grid) {
        grid_menu(ui, session);
    }
    if on(BarItem::Tools) {
        for (tool, label) in Tool::ALL {
            if widgets::icon_segment(ui, session.tool == tool, label, |painter, rect, color| draw_tool(painter, rect, color, tool)).on_hover_text(keymap::hint(tool.action())).clicked() {
                session.tool = tool;
            }
        }
    }
}

/// The picture of a tool.
fn draw_tool(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32, tool: Tool) {
    use egui::{Shape, Stroke, pos2};
    // In fourteenths of the square.
    let at = |x: f32, y: f32| pos2(rect.left() + x * rect.width() / 14.0, rect.top() + y * rect.height() / 14.0);
    let thin = Stroke::new(1.2_f32, color);
    let line = |points: &[(f32, f32)]| painter.add(Shape::line(points.iter().map(|p| at(p.0, p.1)).collect(), thin));
    let ring = |points: &[(f32, f32)]| painter.add(Shape::closed_line(points.iter().map(|p| at(p.0, p.1)).collect(), thin));
    let fill = |points: &[(f32, f32)], color| painter.add(Shape::convex_polygon(points.iter().map(|p| at(p.0, p.1)).collect(), color, Stroke::NONE));
    match tool {
        Tool::Pointer => {
            ring(&[(3.0, 1.0), (3.0, 11.5), (5.8, 9.0), (7.8, 13.2), (9.6, 12.4), (7.7, 8.4), (11.3, 8.2)]);
        }
        // A stretch between two ends.
        Tool::Time => {
            fill(&[(3.0, 3.5), (11.0, 3.5), (11.0, 10.5), (3.0, 10.5)], color.gamma_multiply(0.35));
            line(&[(3.0, 1.0), (3.0, 13.0)]);
            line(&[(11.0, 1.0), (11.0, 13.0)]);
        }
        Tool::Pen => {
            ring(&[(1.5, 12.5), (2.4, 9.0), (10.0, 1.4), (12.6, 4.0), (5.0, 11.6)]);
            line(&[(8.2, 3.2), (10.8, 5.8)]);
        }
        Tool::Erase => {
            fill(&[(1.2, 8.8), (4.8, 5.2), (9.0, 9.4), (5.4, 13.0)], color.gamma_multiply(0.35));
            ring(&[(1.2, 8.8), (8.8, 1.2), (13.0, 5.4), (5.4, 13.0)]);
            line(&[(4.8, 5.2), (9.0, 9.4)]);
        }
        // A bar in two, and the cut.
        Tool::Slice => {
            ring(&[(0.8, 4.5), (6.4, 4.5), (4.8, 9.5), (0.8, 9.5)]);
            ring(&[(9.2, 4.5), (13.2, 4.5), (13.2, 9.5), (7.6, 9.5)]);
            line(&[(9.2, 1.0), (4.8, 13.0)]);
        }
        Tool::Brush => {
            fill(&[(1.0, 13.0), (2.6, 8.8), (4.6, 7.8), (6.4, 9.6), (5.4, 11.8)], color);
            ring(&[(5.6, 7.0), (11.4, 1.2), (12.8, 2.6), (7.2, 8.6)]);
        }
    }
}

/// The File menu.
fn file_menu(ui: &mut Ui, session: &mut Session) {
    let file = widgets::segment(ui, false, "File");
    egui::Popup::menu(&file).show(|ui| {
        for (action, label, shortcut) in [
            (FileAction::New, "New Project", Action::New),
            (FileAction::Open, "Open…", Action::Open),
            (FileAction::Save, "Save", Action::Save),
            (FileAction::SaveAs, "Save As…", Action::SaveAs),
            (FileAction::Close, "Close Project", Action::CloseProject),
            (FileAction::Quit, "Quit", Action::Quit),
        ] {
            // These sit just above Quit.
            if action == FileAction::Quit {
                if widgets::menu_item_shortcut(ui, "Render…", &keymap::text(Action::Render)).clicked() {
                    session.show_render = true;
                }
                if widgets::menu_item(ui, "Multiplayer…").clicked() {
                    session.multiplayer.open = true;
                }
                if widgets::menu_item_shortcut(ui, format!("{}…", crate::report::BOX), &keymap::text(Action::Report)).clicked() {
                    session.report_request = true;
                }
            }
            if widgets::menu_item_shortcut(ui, label, &keymap::text(shortcut)).clicked() {
                session.file_request = Some(action);
            }
        }
    });
}

/// How takes are recorded: what a loop's passes make, the count-in, and whether notes go to the grid.
fn recording_menu(ui: &mut Ui, project: &mut Project) {
    let comp = widgets::segment(ui, false, if project.settings.comping { "Comp" } else { "Overdub" }).on_hover_text("Recording options");
    widgets::panel(&comp, comp.id.with("recording"), widgets::Opener::Below, |ui| {
        let settings = &mut project.settings;
        widgets::menu_heading(ui, "Loop recording");
        widgets::menu_value(ui, &mut settings.comping, true, "Comp: one take per loop pass");
        widgets::menu_value(ui, &mut settings.comping, false, "Overdub: merge passes into the clip");
        widgets::menu_heading(ui, "Count-in");
        for (bars, label) in [(0, "Off"), (1, "1 bar"), (2, "2 bars")] {
            widgets::menu_value(ui, &mut settings.count_in, bars, label);
        }
        if widgets::menu_choice(ui, settings.input_quantize, "Quantize recorded notes to the grid").clicked() {
            settings.input_quantize = !settings.input_quantize;
        }
    });
}

/// The grid: off, as fine as the zoom, or of one size.
fn grid_menu(ui: &mut Ui, session: &mut Session) {
    widgets::Dropdown::new("snap").show(ui, format!("Grid {}", session.grid.label()), |ui| {
        widgets::menu_value(ui, &mut session.grid, Grid::Off, "Off");
        let auto = matches!(session.grid, Grid::Auto(_));
        if widgets::menu_choice(ui, auto, "Auto").on_hover_text("The grid follows the zoom in each view; finer and coarser make its lines denser or sparser").clicked() && !auto {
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
        if widgets::division_menu(ui, &mut beats, &Grid::values(), matches!(session.grid, Grid::Fixed(_))) {
            session.grid = Grid::Fixed(beats);
        }
    });
}

/// The right end of the transport bar: Settings, the latest status message, and the audio engine,
/// whose text gives way to just its dot when there is no `room`.
fn status(ui: &mut Ui, session: &mut Session, audio: &AudioEngine, room: bool, settings: &crate::config::Settings) {
    if widgets::segment(ui, session.show_settings, "Settings").on_hover_text("Settings shared by every project").clicked() {
        session.show_settings = !session.show_settings;
    }
    if !BarItem::Engine.shown(settings) {
        return status_message(ui, session);
    }
    let (color, text) = match &audio.status {
        Some(status) => (
            if audio.error.is_some() || audio.xruns() > 0 { theme::mute() } else { theme::live() },
            format!("{} · {} kHz · {:.0}%", status.host, status.sample_rate as f32 / 1000.0, audio.load() * 100.0),
        ),
        None if audio.is_opening() => (theme::text_dim(), "Opening audio…".to_string()),
        None => (theme::arm(), "No audio".to_string()),
    };
    let shown = if room { format!("⏺ {text}") } else { "⏺".into() };
    if widgets::status_segment(ui, session.show_audio_settings, shown, color)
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
            widgets::aside_cell(ui, message);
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
        let text = if tab.dirty { format!("{} •", tab.name) } else { tab.name.clone() };
        let response = widgets::segment(ui, front, text).on_hover_text(tab.path.as_ref().map_or("Not saved yet".into(), |p| p.display().to_string()));
        if response.clicked() {
            session.project_request = Some(ProjectRequest::Show(i));
        }
        if response.middle_clicked() {
            session.project_request = Some(ProjectRequest::Close(i));
        }
        response.context_menu(|ui| {
            if widgets::menu_item_shortcut(ui, "Close", &keymap::text(Action::CloseProject)).clicked() {
                session.project_request = Some(ProjectRequest::Close(i));
            }
        });
    }
    if widgets::segment(ui, false, "+").on_hover_text(format!("New project ({})", keymap::text(Action::New))).clicked() {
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
            let edit = widgets::text_field(ui, &mut layouts.list[i].name, "Name");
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
        let response = widgets::tab_button(ui, layouts.current == i, &layouts.list[i].name);
        if response.clicked() {
            layouts.current = i;
        }
        if response.double_clicked() {
            ui.data_mut(|d| d.insert_temp(egui::Id::new("layout_rename"), i));
        }
        response.context_menu(|ui| {
            if widgets::menu_item(ui, "Rename").clicked() {
                ui.data_mut(|d| d.insert_temp(egui::Id::new("layout_rename"), i));
                ui.close();
            }
            if widgets::menu_item(ui, "Duplicate").clicked() {
                layouts.current = i;
                layouts.duplicate(None);
                ui.close();
            }
            if ui.add_enabled_ui(layouts.list.len() > 1, |ui| widgets::menu_item(ui, "Delete")).inner.clicked() {
                remove = Some(i);
                ui.close();
            }
        });
    }
    if let Some(i) = remove {
        layouts.remove(i);
    }
    if widgets::segment(ui, false, "+").on_hover_text("New layout from this one").clicked() {
        layouts.duplicate(Some("Layout".into()));
        ui.data_mut(|d| d.insert_temp(egui::Id::new("layout_rename"), session.layouts.current));
    }
}

/// The Panels menu: where each panel goes, and the tabbed panels.
fn panels_menu(ui: &mut Ui, session: &mut Session) {
    use crate::ui::layout;
    let mut request = None;
    let button = widgets::segment(ui, false, "Panels").on_hover_text("Choose where each panel goes, and make tabbed panels");
    widgets::panel(&button, button.id.with("panels"), widgets::Opener::Below, |ui| {
        ui.set_width(480.0);
        widgets::tables(ui, |ui| {
            request = layout::menu(ui, session.layouts.current(), &session.tabbed_panels);
            layout::tabbed_editor(ui, session);
        });
    });
    if let Some(request) = request {
        let at = ui.ctx().content_rect().center() - egui::vec2(300.0, 200.0);
        apply_layout_request(session, request, at);
    }
}

/// Carries out a layout request: places a panel or takes it out, or shows, hides or pins its window.
pub fn apply_layout_request(session: &mut Session, request: crate::ui::layout::Request, at: egui::Pos2) {
    use crate::ui::layout::Request;
    match request {
        Request::Place(panel, dock) => session.layouts.current_mut().place(panel, dock, at),
        Request::Remove(panel) => session.layouts.current_mut().remove(&panel),
        Request::Show(panel, shown) => session.layouts.show_window(&panel, shown),
        Request::Stand(panel, standing) => {
            if let Some(window) = session.layouts.current_mut().window_mut(&panel) {
                window.standing = standing;
            }
        }
    }
}
