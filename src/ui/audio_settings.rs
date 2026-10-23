use eframe::egui::{self, RichText};

use super::theme;
use crate::audio::{self, AudioEngine, BufferSize};
use crate::session::Session;

#[derive(Clone, Default)]
struct DeviceCache {
    host: Option<cpal::HostId>,
    devices: Vec<String>,
}

pub fn show(ctx: &egui::Context, session: &mut Session, engine: &mut AudioEngine, midi: &mut crate::midi_input::MidiInputs) {
    if !session.show_audio_settings {
        return;
    }
    let cache_id = egui::Id::new("audio_device_cache");
    let mut open = true;
    egui::Window::new("Audio")
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .default_width(380.0)
        .show(ctx, |ui| {
            if super::window::header(ui, "Audio", None, |_| {}) {
                open = false;
            }
            let hosts = audio::available_hosts();
            let mut settings = engine.settings.clone();
            let current_host = settings
                .host
                .or_else(|| hosts.first().copied());

            let mut cache: DeviceCache = ui.data(|d| d.get_temp(cache_id)).unwrap_or_default();
            if cache.host != current_host {
                cache = DeviceCache {
                    host: current_host,
                    devices: current_host.map(audio::output_devices).unwrap_or_default(),
                };
            }

            super::widgets::form(ui, |form| {
                form.row("Driver", |ui| {
                    egui::ComboBox::from_id_salt("audio_host")
                        .width(240.0)
                        .selected_text(settings.host.map_or("Automatic", audio::host_name))
                        .show_ui(ui, |ui| {
                            crate::ui::widgets::menu_value(ui, &mut settings.host, None, "Automatic");
                            for host in &hosts {
                                crate::ui::widgets::menu_value(ui, &mut settings.host, Some(*host), audio::host_name(*host));
                            }
                        });
                });

                form.row("Output", |ui| {
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("audio_device")
                            .width(210.0)
                            .selected_text(settings.device.clone().unwrap_or_else(|| "Default".into()))
                            .show_ui(ui, |ui| {
                                crate::ui::widgets::menu_value(ui, &mut settings.device, None, "Default");
                                for name in &cache.devices {
                                    crate::ui::widgets::menu_value(ui, &mut settings.device, Some(name.clone()), name);
                                }
                            });
                        if ui.small_button("⟳").on_hover_text("Rescan devices").clicked() {
                            cache.devices = current_host.map(audio::output_devices).unwrap_or_default();
                        }
                    });
                });

                form.row("Buffer", |ui| {
                    egui::ComboBox::from_id_salt("audio_buffer")
                        .width(240.0)
                        .selected_text(settings.buffer.label())
                        .show_ui(ui, |ui| {
                            for option in BufferSize::OPTIONS {
                                crate::ui::widgets::menu_value(ui, &mut settings.buffer, option, option.label());
                            }
                        });
                });
            });

            if settings.host != engine.settings.host {
                settings.device = None;
            }
            ui.data_mut(|d| d.insert_temp(cache_id, cache));
            if settings != engine.settings {
                engine.settings = settings;
                engine.restart();
            }

            ui.separator();
            match &engine.status {
                Some(status) => {
                    super::widgets::form(ui, |form| {
                        for (label, value) in [
                            ("Driver", status.host.clone()),
                            ("Device", status.device.clone()),
                            ("Format", format!("{} Hz · {} ch · {}", status.sample_rate, status.channels, status.format)),
                            ("Buffer", status.buffer.map_or("Driver default".into(), |n| {
                                format!("{n} samples ({:.1} ms)", n as f32 / status.sample_rate as f32 * 1000.0)
                            })),
                            ("DSP load", format!("{:.0}%", engine.load() * 100.0)),
                            ("Dropouts", engine.xruns().to_string()),
                        ] {
                            form.row(label, |ui| {
                                ui.add_space(8.0);
                                ui.label(value);
                            });
                        }
                    });
                }
                None => {
                    ui.label(RichText::new("Audio engine stopped").color(theme::text_dim()));
                }
            }
            if let Some(error) = &engine.error {
                ui.label(RichText::new(error).color(theme::arm()));
            }
            ui.horizontal(|ui| {
                if ui.button("Restart").clicked() {
                    engine.restart();
                }
                if engine.is_running() && ui.button("Stop").clicked() {
                    engine.stop();
                }
            });
            ui.add_space(8.0);
            ui.separator();
            crate::ui::widgets::section_label(ui, "MIDI inputs");
            if midi.ports.is_empty() {
                ui.label(RichText::new("No MIDI devices found").color(theme::text_dim()));
            }
            let mut toggle = None;
            for port in &midi.ports {
                ui.horizontal(|ui| {
                    let mut enabled = port.enabled;
                    if ui.checkbox(&mut enabled, &port.name).changed() {
                        toggle = Some((port.name.clone(), enabled));
                    }
                    if port.enabled && !port.connected {
                        ui.label(RichText::new("unavailable").size(11.0).color(theme::arm()));
                    }
                });
            }
            if let Some((name, enabled)) = toggle {
                midi.set_enabled(&name, enabled);
            }
            if let Some(error) = &midi.error {
                ui.label(RichText::new(error).size(11.0).color(theme::arm()));
            }
            let mut mpe = midi.mpe();
            if ui.checkbox(&mut mpe, "MPE").on_hover_text("Each note on its own channel with per-note pitch bend (±48 semitones), pressure and CC 74 timbre. Off folds every channel onto one.").changed() {
                midi.set_mpe(mpe);
            }
            ui.label(RichText::new("Input plays the open device editor's track, else the selected track.").size(11.0).color(theme::text_dim()));
        });
    session.show_audio_settings = open;
}
