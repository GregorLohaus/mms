use eframe::egui::{self};

use super::widgets;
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
    let open = super::window::dialog(ctx, "Audio", |_| {}, |ui| {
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

    widgets::table(ui, |table| {
        table.heading("Output");
        table.row("Driver", |ui| {
            let choices = std::iter::once((None, "Automatic")).chain(hosts.iter().map(|h| (Some(*h), audio::host_name(*h))));
            widgets::Dropdown::new("audio_host").show_value(ui, &mut settings.host, choices);
        });
        table.row("Device", |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::segment(ui, false, "⟳").on_hover_text("Rescan devices").clicked() {
                    cache.devices = current_host.map(audio::output_devices).unwrap_or_default();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let choices = std::iter::once((None, "Default".to_string())).chain(cache.devices.iter().map(|n| (Some(n.clone()), n.clone())));
                    widgets::Dropdown::new("audio_device").show_value(ui, &mut settings.device, choices);
                });
            });
        });
        table.row("Buffer", |ui| {
            widgets::Dropdown::new("audio_buffer").show_value(ui, &mut settings.buffer, BufferSize::OPTIONS.map(|o| (o, o.label())));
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

    widgets::table(ui, |table| {
        use crate::config::Oversampling;
        table.heading("Quality");
        let config = crate::config::settings();
        table.row("Oversampling", |ui| {
            for o in Oversampling::ALL {
                let hint = "How many times faster than the output built-in instruments and effects may run what they shape, so what the shaping adds above what the output can hold is filtered away instead of folding back as harsh tones. Higher sounds cleaner and costs more DSP load.";
                if widgets::segment(ui, config.oversampling == o, o.label()).on_hover_text(hint).clicked() && config.oversampling != o {
                    crate::config::edit_settings(|c| c.oversampling = o);
                    engine.set_oversampling(o);
                }
            }
        });
        table.row("When rendering", |ui| {
            for o in Oversampling::ALL {
                if widgets::segment(ui, config.render_oversampling == o, o.label()).on_hover_text("The same for renders, bounces and exports, which needn't keep up with playing").clicked() {
                    crate::config::edit_settings(|c| c.render_oversampling = o);
                }
            }
        });
    });

    widgets::table(ui, |table| {
        table.heading("Engine");
        match &engine.status {
            Some(status) => {
                table.text("Driver", &status.host);
                table.text("Device", &status.device);
                table.text("Format", format!("{} Hz · {} ch · {}", status.sample_rate, status.channels, status.format));
                table.text(
                    "Buffer",
                    status.buffer.map_or("Driver default".into(), |n| format!("{n} samples ({:.1} ms)", n as f32 / status.sample_rate as f32 * 1000.0)),
                );
                let delay = engine.output_delay();
                table.text("Output delay", if delay > 0 { format!("{:.1} ms ({delay} samples)", delay as f32 / status.sample_rate as f32 * 1000.0) } else { "Not reported".into() })
                    .on_hover_text("How long the device takes to play what mms gives it, as its driver reports; the playhead waits for it");
                table.text("DSP load", format!("{:.0}%", engine.load() * 100.0));
                table.text("Dropouts", engine.xruns().to_string());
            }
            None => {
                table.line(|ui| widgets::note_cell(ui, "Audio engine stopped", 0.0));
            }
        }
        if let Some(error) = &engine.error {
            table.line(|ui| widgets::warning_cell(ui, error, 0.0).on_hover_text(error));
        }
        table.line(|ui| {
            if widgets::segment(ui, false, "Restart").clicked() {
                engine.restart();
            }
            if engine.is_running() && widgets::segment(ui, false, "Stop").clicked() {
                engine.stop();
            }
        });
    });

    widgets::table(ui, |table| {
        table.heading("MIDI inputs");
        if midi.ports.is_empty() {
            table.line(|ui| widgets::note_cell(ui, "No MIDI devices found", 0.0));
        }
        let mut toggle = None;
        for port in &midi.ports {
            table.row(&port.name, |ui| {
                if widgets::segment(ui, port.enabled, if port.enabled { "On" } else { "Off" }).clicked() {
                    toggle = Some((port.name.clone(), !port.enabled));
                }
                if port.enabled && !port.connected {
                    widgets::warning_cell(ui, "Unavailable", 0.0);
                }
            });
        }
        if let Some((name, enabled)) = toggle {
            midi.set_enabled(&name, enabled);
        }
        if let Some(error) = &midi.error {
            table.line(|ui| widgets::warning_cell(ui, error, 0.0).on_hover_text(error));
        }
        let mpe = midi.mpe();
        let flipped = table.row("MPE", |ui| {
            widgets::segment(ui, mpe, if mpe { "On" } else { "Off" })
                .on_hover_text("Each note on its own channel with per-note pitch bend (±48 semitones), pressure and CC 74 timbre. Off folds every channel onto one.")
                .clicked()
        });
        if flipped {
            midi.set_mpe(!mpe);
        }
        table.line(|ui| widgets::note_cell(ui, "Input plays the open device editor's track, else the selected track.", 0.0));
    });
    });
    session.show_audio_settings = open;
}
