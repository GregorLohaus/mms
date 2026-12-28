use eframe::egui::{self};

use super::widgets;
use crate::audio::{self, AudioEngine, BufferSize};
use crate::session::Session;

#[derive(Clone, Default)]
struct DeviceCache {
    host: Option<cpal::HostId>,
    devices: Vec<String>,
    inputs: Vec<String>,
}

pub fn show(ctx: &egui::Context, session: &mut Session, engine: &mut AudioEngine, midi: &mut crate::midi_input::MidiInputs) {
    if !session.show_audio_settings {
        return;
    }
    let cache_id = egui::Id::new("audio_device_cache");
    let open = super::window::dialog(ctx, "Audio", |_| {}, |ui| {
    let hosts = audio::available_hosts();
    let mut settings = engine.settings.clone();
    let current_host = settings.host.or_else(|| audio::automatic_host(&hosts));

    let mut cache: DeviceCache = ui.data(|d| d.get_temp(cache_id)).unwrap_or_default();
    if cache.host != current_host {
        let (devices, inputs) = current_host.map(|h| engine.devices(h)).unwrap_or_default();
        cache = DeviceCache { host: current_host, devices, inputs };
    }

    widgets::table(ui, |table| {
        table.heading("Output");
        table.row("Driver", |ui| {
            let choices = std::iter::once((None, "Automatic")).chain(hosts.iter().map(|h| (Some(*h), audio::host_name(*h))));
            widgets::Dropdown::new("audio_host").picks_on_enter().show_value(ui, &mut settings.host, choices);
        });
        table.row("Device", |ui| {
            if widgets::at_end(ui, |ui| widgets::segment(ui, false, "⟳").on_hover_text("Rescan devices").clicked()) {
                (cache.devices, cache.inputs) = current_host.map(|h| engine.devices(h)).unwrap_or_default();
                engine.rescan_inputs();
            }
            let choices = std::iter::once((None, "Default".to_string())).chain(cache.devices.iter().map(|n| (Some(n.clone()), n.clone())));
            widgets::Dropdown::new("audio_device").picks_on_enter().show_value(ui, &mut settings.device, choices);
        });
        table.row("Buffer", |ui| {
            widgets::Dropdown::new("audio_buffer").picks_on_enter().show_value(ui, &mut settings.buffer, BufferSize::OPTIONS.map(|o| (o, o.label())));
        });
        if engine.has_panel() {
            table.line(|ui| {
                let hint = "Opens the ASIO driver's own window: which outputs and inputs it uses, its buffer and rate. If the sound doesn't follow a change there, press Restart.";
                if widgets::segment(ui, false, "Driver Settings…").on_hover_text(hint).clicked() {
                    engine.show_panel();
                }
            });
        }
    });

    let mut input = engine.input_device().map(str::to_string);
    let inputs = engine.inputs();
    widgets::table(ui, |table| {
        table.heading("Input");
        // An ASIO driver is the input as well as the output.
        if engine.has_panel() {
            table.text("Device", inputs.device.as_deref().unwrap_or("None")).on_hover_text("An ASIO driver is used alone, so its own inputs are recorded. Which they are is set in Driver Settings");
        } else {
            table.row("Device", |ui| {
                let choices = std::iter::once((None, "Automatic".to_string())).chain(cache.inputs.iter().map(|n| (Some(n.clone()), n.clone())));
                widgets::Dropdown::new("audio_input").picks_on_enter().show_value(ui, &mut input, choices).on_hover_text("What tracks record and monitor. Automatic takes the output device's own inputs when it has them, else the system's default input");
            });
            match &inputs.device {
                Some(name) if input.is_none() => {
                    table.text("Using", name);
                }
                _ => {}
            }
        }
        if inputs.device.is_some() {
            table.text("Channels", inputs.channels.to_string());
        }
        table.text("System Audio", match &inputs.system {
            Ok(()) if inputs.system_silent => "Open, only silence".to_string(),
            Ok(()) if inputs.system_open => "Recording".to_string(),
            Ok(()) => "Available".to_string(),
            Err(e) => e.clone(),
        })
        .on_hover_text("What every other program plays, as a track's input");
        if let Some(e) = &inputs.error {
            table.warning(e);
        }
        if inputs.silent {
            table.warning(crate::audio::silence_hint(false));
        }
        if inputs.system_silent {
            table.warning(crate::audio::silence_hint(true));
        }
    });
    if input.as_deref() != engine.input_device() {
        crate::config::edit_settings(|c| c.audio_input = input.clone());
        engine.set_input_device(input);
    }

    if settings.host != engine.settings.host {
        settings.device = None;
        // Asked for before the new one plays: with ASIO nothing else can be then.
        engine.stop();
        cache.host = settings.host.or_else(|| audio::automatic_host(&hosts));
        (cache.devices, cache.inputs) = cache.host.map(|h| engine.devices(h)).unwrap_or_default();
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
        table.row("Threads", |ui| {
            let mut threads = config.audio_threads;
            let all = audio::crew::available() as u32;
            let choices = std::iter::once((0, format!("All ({all})"))).chain((1..=all.max(threads)).map(|n| (n, n.to_string())));
            let hint = "On how many threads the tracks play and render at the most. It sounds the same on any number. Playing uses no more of them than make it faster, which leaves the rest for the picture and other programs.";
            widgets::Dropdown::new("audio_threads").picks_on_enter().show_value(ui, &mut threads, choices).on_hover_text(hint);
            if threads != config.audio_threads {
                crate::config::edit_settings(|c| c.audio_threads = threads);
                if engine.is_running() {
                    engine.restart();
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
                table.note("Audio engine stopped");
            }
        }
        if let Some(error) = &engine.error {
            table.warning(error);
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
            table.note("No MIDI devices found");
        }
        let mut toggle = None;
        for port in &midi.ports {
            table.row(&port.name, |ui| {
                let mut enabled = port.enabled;
                if widgets::on_off(ui, &mut enabled).changed() {
                    toggle = Some((port.name.clone(), enabled));
                }
                if port.enabled && !port.connected {
                    widgets::warning_cell(ui, "Unavailable");
                }
            });
        }
        if let Some((name, enabled)) = toggle {
            midi.set_enabled(&name, enabled);
        }
        if let Some(error) = &midi.error {
            table.warning(error);
        }
        let mut mpe = midi.mpe();
        let tip = "Each note on its own channel with per-note pitch bend (±48 semitones), pressure and CC 74 timbre. Off folds every channel onto one.";
        if table.switch("MPE", &mut mpe).on_hover_text(tip).changed() {
            midi.set_mpe(mpe);
        }
        table.note("Input plays the open device editor's track, else the selected track.");
    });
    });
    session.show_audio_settings = open;
}
