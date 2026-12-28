use eframe::egui::{self};

use super::{hints, theme, widgets};
use crate::keymap::{self, Action, Scope};
use crate::model::AudioExport;
use crate::session::Session;

/// Theme and waveform colouring. These belong to the user, not the project, so they live outside it.
fn appearance(ui: &mut egui::Ui) {
    let themes = theme::themes();
    let current = theme::name();
    widgets::table(ui, |table| {
        table.heading("Appearance");
        table.row("Theme", |ui| {
            widgets::at_end(ui, |ui| {
                if widgets::segment(ui, false, "Open Folder").on_hover_text("Put .toml themes here; template.toml.example lists every colour").clicked()
                    && let Some(dir) = crate::platform::config_dir().map(|d| d.join("themes"))
                {
                    let _ = std::fs::create_dir_all(&dir);
                    crate::platform::open_path(&dir);
                }
                if widgets::segment(ui, false, "Reload").on_hover_text("Read the theme files again").clicked() {
                    let _ = theme::switch(ui.ctx(), &current);
                }
            });
            let mut pick = None;
            widgets::Dropdown::new("theme").show(ui, &current, |ui| {
                for (heading, dark) in [("Dark", true), ("Light", false)] {
                    widgets::menu_heading(ui, heading);
                    for (name, _) in themes.iter().filter(|(_, t)| t.as_ref().is_ok_and(|t| t.dark == dark)) {
                        if widgets::menu_choice(ui, *name == current, name).clicked() {
                            pick = Some(name.clone());
                        }
                    }
                }
                for (name, e) in themes.iter().filter_map(|(n, t)| t.as_ref().err().map(|e| (n, e))) {
                    widgets::warning(ui, format!("{name}: {e}"));
                }
            });
            if let Some(name) = pick {
                let _ = theme::switch(ui.ctx(), &name);
            }
        });
        table.row("Waveforms", |ui| {
            let now = theme::wave_colors();
            for colors in theme::WaveColors::ALL {
                if widgets::segment(ui, now == colors, colors.label()).clicked() && now != colors {
                    theme::set_wave_colors(colors);
                }
            }
        });
        table.row("Clip opacity", |ui| {
            let mut opacity = (crate::config::settings().clip_opacity * 100.0).round();
            let slider = egui::Slider::new(&mut opacity, 0.0..=100.0).suffix(" %").fixed_decimals(0);
            if widgets::fill_slider(ui, slider).on_hover_text("How solid clips are in the arranger; lower lets the grid show through them").changed() {
                crate::config::edit_settings(|c| c.clip_opacity = (opacity.round() / 100.0).clamp(0.0, 1.0));
            }
        });
        table.row("Device parameters", |ui| {
            let now = crate::config::settings().device_params;
            for params in crate::config::DeviceParams::ALL {
                let hint = match params {
                    crate::config::DeviceParams::Bars => "Built-in devices list their parameters as bars, like plugins",
                    crate::config::DeviceParams::Knobs => "Built-in devices show their parameters as knobs",
                };
                if widgets::segment(ui, now == params, params.label()).on_hover_text(hint).clicked() && now != params {
                    crate::config::edit_settings(|c| c.device_params = params);
                }
            }
        });
    });
}

/// How long after an agent's last request the settings still call it connected: they come one by one,
/// with nothing in between that could end.
const CONNECTED: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether agents can work mms, where, and how one is told so.
fn agents(ui: &mut egui::Ui, settings: &mut crate::config::Agents, shown: &crate::mcp::server::Shown) {
    use crate::mcp::agents::Agent;
    use crate::mcp::server::{Found, State};
    let status = shown.get();
    widgets::table(ui, |table| {
        table.heading("Agents");
        table.switch("Agents can use mms", &mut settings.on).on_hover_text("Coding agents on this computer get tools to look at the project, change it and work the window, over the Model Context Protocol (MCP). Only those that were given the address can use them");
        if !settings.on {
            return;
        }
        let (address, found) = match &status.state {
            State::On(address, found) => (address, *found),
            State::Failed(why) => {
                table.warning(why);
                return;
            }
            State::Off | State::Starting => {
                table.note("Starting…");
                return;
            }
        };
        let url = address.url();
        table.row("Address", |ui| {
            if widgets::at_end(ui, |ui| widgets::segment(ui, false, "Copy").clicked()) {
                ui.ctx().copy_text(url.clone());
                settings.moved = false;
            }
            crate::report::screen::hide(&widgets::text_cell(ui, &url).on_hover_text("Its end is a key that lets in whoever has it"));
        });
        match found {
            Found::Aside => {
                table.warning("Another mms is open and has the address that agents were told. This one has another until that one is closed, and agents use this one only if they are told it.");
            }
            _ if settings.moved => {
                table.warning("The address has changed, as another program has taken the port it was at. Agents don't find mms until it is added to them again.");
            }
            _ => {}
        }
        table.row("Connected", |ui| {
            let ago = |at: &std::time::Instant| match at.elapsed().as_secs() {
                0..60 => "now".to_string(),
                s @ 60..3600 => format!("{} min ago", s / 60),
                s => format!("{} h ago", s / 3600),
            };
            match status.seen.as_slice() {
                [] => widgets::note_cell(ui, "No agent since mms was started"),
                seen => widgets::text_cell(ui, seen.iter().map(|(name, at)| format!("{name} ({})", ago(at))).collect::<Vec<_>>().join(", ")),
            };
            if status.seen.iter().any(|(_, at)| at.elapsed() < CONNECTED) {
                ui.ctx().request_repaint_after(CONNECTED);
            }
        });
        table.note("To add mms to an agent, run its command in a terminal:");
        let current = Agent::ALL.iter().position(|a| *a == settings.shown);
        if let Some(picked) = table.choices(&Agent::ALL.map(Agent::label), current) {
            settings.shown = Agent::ALL[picked];
        }
        let command = settings.shown.command(&url, settings.moved || found == Found::Aside);
        crate::report::screen::hide(&table.paragraph(&command));
        if table.button("Copy Command", true).clicked() {
            table.ui().ctx().copy_text(command);
            settings.moved = false;
        }
        table.note(settings.shown.note());
    });
}

/// A folder in a list: a line with its path (red when it is missing) and the buttons `buttons`
/// adds at its end, from the right.
fn folder_line(table: &mut widgets::Table<'_>, dir: &std::path::Path, buttons: impl FnOnce(&mut egui::Ui)) {
    table.line(|ui| {
        widgets::at_end(ui, buttons);
        let path = dir.display().to_string();
        let cell = if dir.is_dir() { widgets::text_cell(ui, &path) } else { widgets::warning_cell(ui, &path) };
        cell.on_hover_text(path);
    });
}

pub fn show(ctx: &egui::Context, session: &mut Session) {
    if !session.show_settings {
        return;
    }
    let place = crate::config::dir().map_or("config.toml".to_string(), |d| d.join("config.toml").display().to_string());
    let controls = |ui: &mut egui::Ui| {
        widgets::caption_cell(ui, "Shared by every project").on_hover_text(format!("Kept in {place}"));
    };
    let open = super::window::dialog(ctx, "Settings", controls, |ui| {
        appearance(ui);
        let mut config = crate::config::settings();
        let before = config.clone();
        let settings = &mut config;
        widgets::table(ui, |table| {
            table.heading("Browser folders");
            let (mut remove, mut swap) = (None, None);
            let count = settings.browser_folders.len();
            for (i, root) in settings.browser_folders.iter().enumerate() {
                folder_line(table, root, |ui| {
                    if widgets::segment(ui, false, "×").on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                    if ui.add_enabled_ui(i + 1 < count, |ui| widgets::segment(ui, false, "⏷")).inner.on_hover_text("Later in the browser").clicked() {
                        swap = Some((i, i + 1));
                    }
                    if ui.add_enabled_ui(i > 0, |ui| widgets::segment(ui, false, "⏶")).inner.on_hover_text("Earlier in the browser").clicked() {
                        swap = Some((i, i - 1));
                    }
                });
            }
            if let Some(i) = remove {
                settings.browser_folders.remove(i);
            }
            if let Some((a, b)) = swap {
                settings.browser_folders.swap(a, b);
            }
            table.line(|ui| {
                if widgets::segment(ui, false, "+ Add Folder…").clicked()
                    && let Some(dir) = crate::platform::file_dialog().set_title("Add browser folder").pick_folder()
                    && !settings.browser_folders.contains(&dir)
                {
                    crate::sandbox::keep(&dir);
                    settings.browser_folders.push(dir);
                }
            });
        });
        widgets::table(ui, |table| {
            table.heading("Preview and import");
            table.switch("Play when selected", &mut settings.preview_autoplay);
            table.row("Preview volume", |ui| widgets::volume_slider(ui, &mut settings.preview_volume));
            table.switch("Stretch on import", &mut settings.auto_stretch);
        });
        widgets::table(ui, |table| {
            table.heading("Export");
            table.row("Audio clips as", |ui| {
                for format in AudioExport::ALL {
                    if widgets::segment(ui, settings.audio_export == format, format.key().to_uppercase()).clicked() {
                        settings.audio_export = format;
                    }
                }
            });
            table.row("Video quality (CRF)", |ui| widgets::fill_slider(ui, egui::Slider::new(&mut settings.video_quality, 14..=35))).on_hover_text("Lower is better quality and larger files");
        });
        widgets::table(ui, |table| {
            table.heading("Multiplayer");
            let user = crate::platform::user();
            table.row("Your name", |ui| widgets::text_field(ui, &mut settings.name, &user)).on_hover_text("What the others see when you edit a project together");
            table.row("Relay", |ui| widgets::text_field(ui, &mut settings.relay, "Public ones"))
                .on_hover_text("Where two computers can't reach one another directly, what they say goes through a relay, encrypted. The address of an iroh relay of your own makes that faster");
        });
        agents(ui, &mut settings.agents, &session.agents);
        if config != before {
            crate::config::set_settings(config);
        }
        let mut changed = false;
        let searched_key = egui::Id::new("settings_always_searched");
        let mut searched: bool = ui.data(|d| d.get_temp(searched_key)).unwrap_or(false);
        widgets::table(ui, |table| {
            table.heading("Plugin folders");
            let mut remove = None;
            for (i, dir) in session.plugin_paths.iter().enumerate() {
                folder_line(table, dir, |ui| {
                    if widgets::segment(ui, false, "×").on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                session.plugin_paths.remove(i);
                changed = true;
            }
            table.line(|ui| {
                if widgets::segment(ui, false, "+ Add Folder…").on_hover_text("CLAP, VST3 and OFX plugins in this folder and up to three levels below are scanned").clicked()
                    && let Some(dir) = crate::platform::file_dialog().set_title("Add plugin folder").pick_folder()
                    && !session.plugin_paths.contains(&dir)
                {
                    crate::sandbox::keep(&dir);
                    session.plugin_paths.push(dir);
                    changed = true;
                }
                let label = if session.scanning_plugins { "Scanning…" } else { "Rescan" };
                if ui.add_enabled_ui(!session.scanning_plugins, |ui| widgets::segment(ui, false, label)).inner.clicked() {
                    session.rescan_plugins = true;
                }
            });
            table.switch("Always searched", &mut searched);
            if searched {
                for format in [crate::model::PluginFormat::Clap, crate::model::PluginFormat::Vst3, crate::model::PluginFormat::Ofx] {
                    for dir in crate::plugin::scan::search_paths(format) {
                        table.row(format.label(), |ui| widgets::note_cell(ui, dir.display().to_string()));
                    }
                }
                if cfg!(target_os = "macos") {
                    table.row(crate::model::PluginFormat::Au.label(), |ui| widgets::note_cell(ui, "Every Audio Unit macOS has".to_string()));
                }
            }
        });
        ui.data_mut(|d| d.insert_temp(searched_key, searched));
        if changed {
            match crate::plugin::scan::save_extra_paths(&session.plugin_paths) {
                Ok(()) => session.rescan_plugins = true,
                Err(e) => session.plugin_error = Some(format!("Could not save plugin folders: {e}")),
            }
        }
        widgets::table(ui, |table| {
            use super::transport::BarItem;
            table.heading("Top bar");
            let settings = crate::config::settings();
            for item in BarItem::ALL {
                let mut shown = item.shown(&settings);
                if table.switch(item.label(), &mut shown).changed() {
                    item.set_shown(shown);
                }
            }
        });
        widgets::table(ui, |table| {
            table.heading("Shortcuts");
            let mut hints = keymap::hints();
            if table.switch(&format!("Hint bars ({})", keymap::text(Action::Hints)), &mut hints).changed() {
                keymap::set_hints(hints);
            }
            table.line(|ui| {
                if widgets::segment(ui, false, "Reset All").on_hover_text("Every shortcut back to its default").clicked() {
                    keymap::reset(None);
                }
            });
        });
        for scope in Scope::ALL {
            let specs: Vec<_> = keymap::specs().iter().filter(|s| s.scopes.first() == Some(&scope)).filter(|s| !matches!(s.action, Action::TabbedWindow(n) if n as usize >= session.tabbed_panels.len())).collect();
            if specs.is_empty() {
                continue;
            }
            widgets::table(ui, |table| {
                table.heading(scope.label());
                for spec in specs {
                    table.row(spec.label, |ui| {
                        hints::keycap(ui, spec.action);
                    });
                }
            });
        }
    });
    session.show_settings = open;
}
