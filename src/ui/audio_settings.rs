use eframe::egui::{self, RichText};

use super::{theme, widgets};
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
        .default_width(420.0)
        .frame(super::window::frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(420.0);
            if super::window::header(ui, "Audio", None, |_| {}) {
                open = false;
            }
            ui.spacing_mut().item_spacing.y = 10.0;
            let hosts = audio::available_hosts();
            let mut settings = engine.settings.clone();
            let current_host = settings.host.or_else(|| hosts.first().copied());

            let mut cache: DeviceCache = ui.data(|d| d.get_temp(cache_id)).unwrap_or_default();
            if cache.host != current_host {
                cache = DeviceCache {
                    host: current_host,
                    devices: current_host.map(audio::output_devices).unwrap_or_default(),
                };
            }

            widgets::form(ui, |form| {
                form.heading("Output");
                form.row("Driver", |ui| {
                    egui::ComboBox::from_id_salt("audio_host")
                        .width(ui.available_width())
                        .selected_text(settings.host.map_or("Automatic", audio::host_name))
                        .show_ui(ui, |ui| {
                            widgets::menu_value(ui, &mut settings.host, None, "Automatic");
                            for host in &hosts {
                                widgets::menu_value(ui, &mut settings.host, Some(*host), audio::host_name(*host));
                            }
                        });
                });
                form.row("Device", |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::segment(ui, false, "⟳").on_hover_text("Rescan devices").clicked() {
                            cache.devices = current_host.map(audio::output_devices).unwrap_or_default();
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            egui::ComboBox::from_id_salt("audio_device")
                                .width(ui.available_width())
                                .selected_text(settings.device.clone().unwrap_or_else(|| "Default".into()))
                                .show_ui(ui, |ui| {
                                    widgets::menu_value(ui, &mut settings.device, None, "Default");
                                    for name in &cache.devices {
                                        widgets::menu_value(ui, &mut settings.device, Some(name.clone()), name);
                                    }
                                });
                        });
                    });
                });
                form.row("Buffer", |ui| {
                    egui::ComboBox::from_id_salt("audio_buffer")
                        .width(ui.available_width())
                        .selected_text(settings.buffer.label())
                        .show_ui(ui, |ui| {
                            for option in BufferSize::OPTIONS {
                                widgets::menu_value(ui, &mut settings.buffer, option, option.label());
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

            widgets::form(ui, |form| {
                use crate::config::Oversampling;
                form.heading("Quality");
                let config = crate::config::settings();
                form.row("Oversampling", |ui| {
                    for o in Oversampling::ALL {
                        let hint = "How many times faster than the output built-in instruments and effects may run what they shape, so what the shaping adds above what the output can hold is filtered away instead of folding back as harsh tones. Higher sounds cleaner and costs more DSP load.";
                        if widgets::segment(ui, config.oversampling == o, o.label()).on_hover_text(hint).clicked() && config.oversampling != o {
                            crate::config::edit_settings(|c| c.oversampling = o);
                            engine.set_oversampling(o);
                        }
                    }
                });
                form.row("When rendering", |ui| {
                    for o in Oversampling::ALL {
                        if widgets::segment(ui, config.render_oversampling == o, o.label()).on_hover_text("The same for renders, bounces and exports, which needn't keep up with playing").clicked() {
                            crate::config::edit_settings(|c| c.render_oversampling = o);
                        }
                    }
                });
            });

            widgets::form(ui, |form| {
                form.heading("Engine");
                match &engine.status {
                    Some(status) => {
                        form.text("Driver", &status.host);
                        form.text("Device", &status.device);
                        form.text("Format", format!("{} Hz · {} ch · {}", status.sample_rate, status.channels, status.format));
                        form.text(
                            "Buffer",
                            status.buffer.map_or("Driver default".into(), |n| format!("{n} samples ({:.1} ms)", n as f32 / status.sample_rate as f32 * 1000.0)),
                        );
                        let delay = engine.output_delay();
                        form.text("Output delay", if delay > 0 { format!("{:.1} ms ({delay} samples)", delay as f32 / status.sample_rate as f32 * 1000.0) } else { "Not reported".into() })
                            .on_hover_text("How long the device takes to play what mms gives it, as its driver reports; the playhead waits for it");
                        form.text("DSP load", format!("{:.0}%", engine.load() * 100.0));
                        form.text("Dropouts", engine.xruns().to_string());
                    }
                    None => {
                        form.line(|ui| widgets::text_cell(ui, RichText::new("Audio engine stopped").color(theme::text_dim()), 0.0));
                    }
                }
                if let Some(error) = &engine.error {
                    form.line(|ui| widgets::text_cell(ui, RichText::new(error).color(theme::arm()), 0.0).on_hover_text(error));
                }
                form.line(|ui| {
                    if widgets::segment(ui, false, "Restart").clicked() {
                        engine.restart();
                    }
                    if engine.is_running() && widgets::segment(ui, false, "Stop").clicked() {
                        engine.stop();
                    }
                });
            });

            widgets::form(ui, |form| {
                form.heading("MIDI inputs");
                if midi.ports.is_empty() {
                    form.line(|ui| widgets::text_cell(ui, RichText::new("No MIDI devices found").color(theme::text_dim()), 0.0));
                }
                let mut toggle = None;
                for port in &midi.ports {
                    form.row(&port.name, |ui| {
                        if widgets::segment(ui, port.enabled, if port.enabled { "On" } else { "Off" }).clicked() {
                            toggle = Some((port.name.clone(), !port.enabled));
                        }
                        if port.enabled && !port.connected {
                            widgets::text_cell(ui, RichText::new("Unavailable").color(theme::arm()), 0.0);
                        }
                    });
                }
                if let Some((name, enabled)) = toggle {
                    midi.set_enabled(&name, enabled);
                }
                if let Some(error) = &midi.error {
                    form.line(|ui| widgets::text_cell(ui, RichText::new(error).color(theme::arm()), 0.0).on_hover_text(error));
                }
                let mpe = midi.mpe();
                let flipped = form.row("MPE", |ui| {
                    widgets::segment(ui, mpe, if mpe { "On" } else { "Off" })
                        .on_hover_text("Each note on its own channel with per-note pitch bend (±48 semitones), pressure and CC 74 timbre. Off folds every channel onto one.")
                        .clicked()
                });
                if flipped {
                    midi.set_mpe(!mpe);
                }
                form.line(|ui| widgets::text_cell(ui, RichText::new("Input plays the open device editor's track, else the selected track.").size(11.0).color(theme::text_dim()), 0.0));
            });
        });
    session.show_audio_settings = open;
}
