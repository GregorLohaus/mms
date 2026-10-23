use eframe::egui::{self, RichText};

use super::{hints, theme, widgets};
use crate::keymap::{self, Action, Scope};
use crate::model::AudioExport;
use crate::session::Session;

/// Theme and waveform colouring. These belong to the user, not the project, so they live outside it.
fn appearance(ui: &mut egui::Ui) {
    widgets::section_label(ui, "Appearance");
    let themes = theme::themes();
    let current = theme::name();
    ui.horizontal(|ui| {
        ui.label(RichText::new("Theme").color(theme::text_dim()));
        let mut pick = None;
        egui::ComboBox::from_id_salt("theme").selected_text(&current).height(420.0).show_ui(ui, |ui| {
            for (heading, dark) in [("Dark", true), ("Light", false)] {
                ui.label(RichText::new(heading).size(11.0).strong().color(theme::text_dim()));
                for (name, _) in themes.iter().filter(|(_, t)| t.as_ref().is_ok_and(|t| t.dark == dark)) {
                    if ui.selectable_label(*name == current, name).clicked() {
                        pick = Some(name.clone());
                    }
                }
            }
            for (name, e) in themes.iter().filter_map(|(n, t)| t.as_ref().err().map(|e| (n, e))) {
                ui.label(RichText::new(format!("{name}: {e}")).color(theme::arm()));
            }
        });
        if let Some(name) = pick {
            let _ = theme::switch(ui.ctx(), &name);
        }
        if ui.small_button("Reload").on_hover_text("Read the theme files again").clicked() {
            let _ = theme::switch(ui.ctx(), &current);
        }
        if ui.small_button("Open Folder").on_hover_text("Put .toml themes here; template.toml.example lists every colour").clicked()
            && let Some(dir) = crate::platform::config_dir().map(|d| d.join("themes"))
        {
            let _ = std::fs::create_dir_all(&dir);
            crate::platform::open_path(&dir);
        }
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Waveforms").color(theme::text_dim()));
        let now = theme::wave_colors();
        widgets::segments(ui, |ui| {
            for colors in theme::WaveColors::ALL {
                if widgets::segment(ui, now == colors, colors.label()).clicked() && now != colors {
                    theme::set_wave_colors(colors);
                }
            }
        });
    });
}

pub fn show(ctx: &egui::Context, session: &mut Session) {
    if !session.show_settings {
        return;
    }
    let mut open = true;
    egui::Window::new("Settings")
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .default_width(460.0)
        .show(ctx, |ui| {
            if super::window::header(ui, "Settings", None, |_| {}) {
                open = false;
            }
            let place = crate::config::dir().map_or("config.toml".to_string(), |d| d.join("config.toml").display().to_string());
            ui.label(RichText::new("Shared by every project").color(theme::text_dim()).size(11.0)).on_hover_text(format!("Kept in {place}"));
            ui.add_space(4.0);
            appearance(ui);
            ui.add_space(8.0);
            let mut config = crate::config::settings();
            let before = config.clone();
            let settings = &mut config;
            widgets::section_label(ui, "Browser folders");
            let mut remove = None;
            let mut swap = None;
            let count = settings.browser_folders.len();
            for (i, root) in settings.browser_folders.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).clicked() {
                        swap = Some((i, i - 1));
                    }
                    if ui.add_enabled(i + 1 < count, egui::Button::new("⏷").small()).clicked() {
                        swap = Some((i, i + 1));
                    }
                    if widgets::close_button(ui).on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                    let color = if root.is_dir() { theme::text() } else { theme::arm() };
                    ui.add(egui::Label::new(RichText::new(root.display().to_string()).color(color)).truncate());
                });
            }
            if let Some(i) = remove {
                settings.browser_folders.remove(i);
            }
            if let Some((a, b)) = swap {
                settings.browser_folders.swap(a, b);
            }
            if ui.button("+ Add Folder…").clicked()
                && let Some(dir) = rfd::FileDialog::new().set_title("Add browser folder").pick_folder()
                && !settings.browser_folders.contains(&dir)
            {
                settings.browser_folders.push(dir);
            }
            ui.add_space(8.0);
            widgets::section_label(ui, "Preview");
            ui.checkbox(&mut settings.preview_autoplay, "Play files when selected in the browser");
            ui.horizontal(|ui| {
                ui.label(RichText::new("Preview volume").color(theme::text_dim()));
                ui.add(egui::Slider::new(&mut settings.preview_volume, -60.0..=6.0).suffix(" dB").fixed_decimals(1));
            });
            ui.add_space(8.0);
            widgets::section_label(ui, "Import");
            ui.checkbox(&mut settings.auto_warp, "Detect tempo and warp audio to the grid when importing");
            ui.add_space(8.0);
            widgets::section_label(ui, "Export");
            ui.horizontal(|ui| {
                ui.label(RichText::new("Audio clips as").color(theme::text_dim()));
                widgets::segments(ui, |ui| {
                    for format in AudioExport::ALL {
                        if widgets::segment(ui, settings.audio_export == format, format.key().to_uppercase()).clicked() {
                            settings.audio_export = format;
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Video quality (CRF)").color(theme::text_dim()));
                ui.add(egui::Slider::new(&mut settings.video_quality, 14..=35))
                    .on_hover_text("Lower is better quality and larger files");
            });
            if config != before {
                crate::config::set_settings(config);
            }
            ui.add_space(8.0);
            widgets::section_label(ui, "Plugin folders");
            let mut changed = false;
            let mut remove = None;
            for (i, dir) in session.plugin_paths.iter().enumerate() {
                ui.horizontal(|ui| {
                    if widgets::close_button(ui).on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                    let color = if dir.is_dir() { theme::text() } else { theme::arm() };
                    ui.add(egui::Label::new(RichText::new(dir.display().to_string()).color(color)).truncate());
                });
            }
            if let Some(i) = remove {
                session.plugin_paths.remove(i);
                changed = true;
            }
            ui.horizontal(|ui| {
                if ui.button("+ Add Folder…").on_hover_text("CLAP, VST3 and OFX plugins in this folder and up to three levels below are scanned").clicked()
                    && let Some(dir) = rfd::FileDialog::new().set_title("Add plugin folder").pick_folder()
                    && !session.plugin_paths.contains(&dir)
                {
                    session.plugin_paths.push(dir);
                    changed = true;
                }
                if ui.add_enabled(!session.scanning_plugins, egui::Button::new(if session.scanning_plugins { "Scanning…" } else { "Rescan" })).clicked() {
                    session.rescan_plugins = true;
                }
            });
            if changed {
                match crate::plugin::scan::save_extra_paths(&session.plugin_paths) {
                    Ok(()) => session.rescan_plugins = true,
                    Err(e) => session.plugin_error = Some(format!("Could not save plugin folders: {e}")),
                }
            }
            ui.collapsing(RichText::new("Always searched").size(11.0).color(theme::text_dim()), |ui| {
                for format in [crate::model::PluginFormat::Clap, crate::model::PluginFormat::Vst3, crate::model::PluginFormat::Ofx] {
                    for dir in crate::plugin::scan::search_paths(format) {
                        ui.label(RichText::new(format!("{}  {}", format.label(), dir.display())).size(11.0).color(theme::text_dim()));
                    }
                }
            });
            ui.add_space(8.0);
            widgets::section_label(ui, "Shortcuts");
            ui.horizontal(|ui| {
                let mut on = keymap::hints();
                if ui.checkbox(&mut on, format!("Show hint bars ({})", keymap::text(Action::Hints))).changed() {
                    keymap::set_hints(on);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Reset All").clicked() {
                        keymap::reset(None);
                    }
                });
            });
            ui.collapsing(RichText::new("All shortcuts").size(11.0).color(theme::text_dim()), |ui| {
                egui::ScrollArea::vertical().max_height(320.0).min_scrolled_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                    for scope in Scope::ALL {
                        ui.add_space(4.0);
                        ui.label(RichText::new(scope.label()).size(11.0).strong().color(theme::text()));
                        egui::Grid::new(("shortcuts", scope)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
                            for spec in keymap::specs().iter().filter(|s| s.scopes.first() == Some(&scope)) {
                                ui.label(RichText::new(spec.label).size(11.0).color(theme::text_dim()));
                                hints::keycap(ui, spec.action);
                                ui.end_row();
                            }
                        });
                    }
                });
            });
        });
    session.show_settings = open;
}
