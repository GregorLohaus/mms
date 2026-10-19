use eframe::egui::{self, RichText};

use super::{theme, widgets};
use crate::model::{AudioExport, Project};
use crate::session::Session;

pub fn show(ctx: &egui::Context, project: &mut Project, session: &mut Session) {
    if !session.show_settings {
        return;
    }
    let mut open = true;
    egui::Window::new("Settings")
        .open(&mut open)
        .resizable(false)
        .collapsible(false)
        .default_width(460.0)
        .show(ctx, |ui| {
            let settings = &mut project.settings;
            widgets::section_label(ui, "Browser folders");
            let mut remove = None;
            let mut swap = None;
            let count = settings.browser_roots.len();
            for (i, root) in settings.browser_roots.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).clicked() {
                        swap = Some((i, i - 1));
                    }
                    if ui.add_enabled(i + 1 < count, egui::Button::new("⏷").small()).clicked() {
                        swap = Some((i, i + 1));
                    }
                    if ui.small_button("🗙").on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                    let color = if root.is_dir() { theme::TEXT } else { theme::ARM };
                    ui.add(egui::Label::new(RichText::new(root.display().to_string()).color(color)).truncate());
                });
            }
            if let Some(i) = remove {
                settings.browser_roots.remove(i);
            }
            if let Some((a, b)) = swap {
                settings.browser_roots.swap(a, b);
            }
            if ui.button("+ Add Folder…").clicked()
                && let Some(dir) = rfd::FileDialog::new().set_title("Add browser folder").pick_folder()
                && !settings.browser_roots.contains(&dir)
            {
                settings.browser_roots.push(dir);
            }
            ui.add_space(8.0);
            widgets::section_label(ui, "Preview");
            ui.checkbox(&mut settings.preview_autoplay, "Play files when selected in the browser");
            ui.horizontal(|ui| {
                ui.label(RichText::new("Preview volume").color(theme::TEXT_DIM));
                ui.add(egui::Slider::new(&mut settings.preview_volume, -60.0..=6.0).suffix(" dB").fixed_decimals(1));
            });
            ui.add_space(8.0);
            widgets::section_label(ui, "Import");
            ui.checkbox(&mut settings.auto_warp, "Detect tempo and warp audio to the grid when importing");
            ui.add_space(8.0);
            widgets::section_label(ui, "Export");
            ui.horizontal(|ui| {
                ui.label(RichText::new("Audio clips as").color(theme::TEXT_DIM));
                for format in AudioExport::ALL {
                    ui.selectable_value(&mut settings.audio_export, format, format.key().to_uppercase());
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Video quality (CRF)").color(theme::TEXT_DIM));
                ui.add(egui::Slider::new(&mut settings.video_quality, 14..=35))
                    .on_hover_text("Lower is better quality and larger files");
            });
            ui.add_space(4.0);
            ui.label(RichText::new("Settings above are saved in the project and are part of its history.").color(theme::TEXT_DIM).size(11.0));
            ui.add_space(8.0);
            widgets::section_label(ui, "Plugin folders (all projects)");
            let mut changed = false;
            let mut remove = None;
            for (i, dir) in session.plugin_paths.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("🗙").on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                    let color = if dir.is_dir() { theme::TEXT } else { theme::ARM };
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
            ui.collapsing(RichText::new("Always searched").size(11.0).color(theme::TEXT_DIM), |ui| {
                for format in [crate::model::PluginFormat::Clap, crate::model::PluginFormat::Vst3, crate::model::PluginFormat::Ofx] {
                    for dir in crate::plugin::scan::search_paths(format) {
                        ui.label(RichText::new(format!("{}  {}", format.label(), dir.display())).size(11.0).color(theme::TEXT_DIM));
                    }
                }
            });
        });
    session.show_settings = open;
}
