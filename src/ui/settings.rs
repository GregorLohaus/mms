use eframe::egui::{self, RichText};

use super::{hints, theme, widgets};
use crate::keymap::{self, Action, Scope};
use crate::model::AudioExport;
use crate::session::Session;

/// Theme and waveform colouring. These belong to the user, not the project, so they live outside it.
/// A switch row in a form, On or Off. Says whether it was flipped.
fn switch(form: &mut widgets::Form<'_>, label: &str, on: &mut bool) -> bool {
    form.row(label, |ui| {
        let flipped = widgets::segment(ui, *on, if *on { "On" } else { "Off" }).clicked();
        if flipped {
            *on = !*on;
        }
        flipped
    })
}

fn appearance(ui: &mut egui::Ui) {
    let themes = theme::themes();
    let current = theme::name();
    widgets::form(ui, |form| {
        form.heading("Appearance");
        form.row("Theme", |ui| {
            let mut pick = None;
            egui::ComboBox::from_id_salt("theme").selected_text(&current).height(420.0).show_ui(ui, |ui| {
                for (heading, dark) in [("Dark", true), ("Light", false)] {
                    widgets::menu_heading(ui, heading);
                    for (name, _) in themes.iter().filter(|(_, t)| t.as_ref().is_ok_and(|t| t.dark == dark)) {
                        if widgets::menu_choice(ui, *name == current, name).clicked() {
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
            if ui.button("Reload").on_hover_text("Read the theme files again").clicked() {
                let _ = theme::switch(ui.ctx(), &current);
            }
            if ui.button("Open Folder").on_hover_text("Put .toml themes here; template.toml.example lists every colour").clicked()
                && let Some(dir) = crate::platform::config_dir().map(|d| d.join("themes"))
            {
                let _ = std::fs::create_dir_all(&dir);
                crate::platform::open_path(&dir);
            }
        });
        form.row("Waveforms", |ui| {
            let now = theme::wave_colors();
            for colors in theme::WaveColors::ALL {
                if widgets::segment(ui, now == colors, colors.label()).clicked() && now != colors {
                    theme::set_wave_colors(colors);
                }
            }
        });
        form.row("Clip opacity", |ui| {
            let mut opacity = (crate::config::settings().clip_opacity * 100.0).round();
            let slider = egui::Slider::new(&mut opacity, 0.0..=100.0).suffix(" %").fixed_decimals(0);
            if widgets::fill_slider(ui, slider).on_hover_text("How solid clips are in the arranger; lower lets the grid show through them").changed() {
                crate::config::edit_settings(|c| c.clip_opacity = (opacity.round() / 100.0).clamp(0.0, 1.0));
            }
        });
        form.row("Device parameters", |ui| {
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

/// A folder in a list: a line with its path (red when it is missing) and the buttons `buttons`
/// adds at its end, from the right.
fn folder_line(form: &mut widgets::Form<'_>, dir: &std::path::Path, buttons: impl FnOnce(&mut egui::Ui)) {
    form.line(|ui| {
        let color = if dir.is_dir() { theme::text() } else { theme::arm() };
        widgets::line_with_buttons(ui, RichText::new(dir.display().to_string()).color(color), buttons).0.on_hover_text(dir.display().to_string());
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
        .frame(egui::Frame::window(&ctx.style()).inner_margin(0))
        .show(ctx, |ui| {
            ui.set_width(460.0);
            let place = crate::config::dir().map_or("config.toml".to_string(), |d| d.join("config.toml").display().to_string());
            let closed = egui::Frame::new().inner_margin(ui.style().spacing.window_margin).show(ui, |ui| {
                super::window::header(ui, "Settings", None, |ui| {
                    ui.label(RichText::new("Shared by every project").color(theme::text_dim()).size(11.0)).on_hover_text(format!("Kept in {place}"));
                })
            });
            if closed.inner {
                open = false;
            }
            // Everything below the header scrolls, so the window fits the screen.
            let room = ui.ctx().content_rect().height() - 140.0;
            egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room.min(640.0)).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                appearance(ui);
                let mut config = crate::config::settings();
                let before = config.clone();
                let settings = &mut config;
                widgets::form(ui, |form| {
                    form.heading("Browser folders");
                    let (mut remove, mut swap) = (None, None);
                    let count = settings.browser_folders.len();
                    for (i, root) in settings.browser_folders.iter().enumerate() {
                        folder_line(form, root, |ui| {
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
                    form.line(|ui| {
                        if widgets::segment(ui, false, "+ Add Folder…").clicked()
                            && let Some(dir) = rfd::FileDialog::new().set_title("Add browser folder").pick_folder()
                            && !settings.browser_folders.contains(&dir)
                        {
                            settings.browser_folders.push(dir);
                        }
                    });
                });
                widgets::form(ui, |form| {
                    form.heading("Preview and import");
                    switch(form, "Play when selected", &mut settings.preview_autoplay);
                    form.row("Preview volume", |ui| widgets::fill_slider(ui, egui::Slider::new(&mut settings.preview_volume, -60.0..=6.0).suffix(" dB").fixed_decimals(1)));
                    switch(form, "Stretch on import", &mut settings.auto_stretch);
                });
                widgets::form(ui, |form| {
                    form.heading("Export");
                    form.row("Audio clips as", |ui| {
                        for format in AudioExport::ALL {
                            if widgets::segment(ui, settings.audio_export == format, format.key().to_uppercase()).clicked() {
                                settings.audio_export = format;
                            }
                        }
                    });
                    form.row("Video quality (CRF)", |ui| widgets::fill_slider(ui, egui::Slider::new(&mut settings.video_quality, 14..=35))).on_hover_text("Lower is better quality and larger files");
                });
                if config != before {
                    crate::config::set_settings(config);
                }
                let mut changed = false;
                let searched_key = egui::Id::new("settings_always_searched");
                let mut searched: bool = ui.data(|d| d.get_temp(searched_key)).unwrap_or(false);
                widgets::form(ui, |form| {
                    form.heading("Plugin folders");
                    let mut remove = None;
                    for (i, dir) in session.plugin_paths.iter().enumerate() {
                        folder_line(form, dir, |ui| {
                            if widgets::segment(ui, false, "×").on_hover_text("Remove").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        session.plugin_paths.remove(i);
                        changed = true;
                    }
                    form.line(|ui| {
                        if widgets::segment(ui, false, "+ Add Folder…").on_hover_text("CLAP, VST3 and OFX plugins in this folder and up to three levels below are scanned").clicked()
                            && let Some(dir) = rfd::FileDialog::new().set_title("Add plugin folder").pick_folder()
                            && !session.plugin_paths.contains(&dir)
                        {
                            session.plugin_paths.push(dir);
                            changed = true;
                        }
                        let label = if session.scanning_plugins { "Scanning…" } else { "Rescan" };
                        if ui.add_enabled_ui(!session.scanning_plugins, |ui| widgets::segment(ui, false, label)).inner.clicked() {
                            session.rescan_plugins = true;
                        }
                    });
                    switch(form, "Always searched", &mut searched);
                    if searched {
                        for format in [crate::model::PluginFormat::Clap, crate::model::PluginFormat::Vst3, crate::model::PluginFormat::Ofx] {
                            for dir in crate::plugin::scan::search_paths(format) {
                                form.row(format.label(), |ui| widgets::text_cell(ui, RichText::new(dir.display().to_string()).color(theme::text_dim()), 0.0));
                            }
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
                widgets::form(ui, |form| {
                    use super::transport::BarItem;
                    form.heading("Top bar");
                    let settings = crate::config::settings();
                    for item in BarItem::ALL {
                        let mut shown = item.shown(&settings);
                        if switch(form, item.label(), &mut shown) {
                            item.set_shown(shown);
                        }
                    }
                });
                widgets::form(ui, |form| {
                    form.heading("Shortcuts");
                    let mut hints = keymap::hints();
                    if switch(form, &format!("Hint bars ({})", keymap::text(Action::Hints)), &mut hints) {
                        keymap::set_hints(hints);
                    }
                    form.line(|ui| {
                        if widgets::segment(ui, false, "Reset All").on_hover_text("Every shortcut back to its default").clicked() {
                            keymap::reset(None);
                        }
                    });
                });
                for scope in Scope::ALL {
                    let specs: Vec<_> = keymap::specs().iter().filter(|s| s.scopes.first() == Some(&scope)).collect();
                    if specs.is_empty() {
                        continue;
                    }
                    widgets::form(ui, |form| {
                        form.heading(scope.label());
                        for spec in specs {
                            form.row(spec.label, |ui| {
                                hints::keycap(ui, spec.action);
                            });
                        }
                    });
                }
            });
        });
    session.show_settings = open;
}
