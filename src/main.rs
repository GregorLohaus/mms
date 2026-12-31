#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod app;
mod audio;
mod audio_data;
mod audio_file;
mod audio_recorder;
mod bounce;
mod changes;
mod config;
mod presets;
mod clip_sample;
mod compositor;
mod demo;
mod export;
mod ffmpeg;
mod file;
mod films;
mod history;
mod keyboard_midi;
mod joining;
mod keymap;
mod launch;
mod library;
mod mcp;
mod midi_file;
mod midi_input;
mod model;
mod multiplayer;
mod nebula;
mod platform;
mod ofx;
mod ops;
mod picture;
mod plugin;
mod recorder;
mod render;
mod report;
mod sampling;
mod sandbox;
#[cfg(windows)]
mod processes;
mod screen;
mod script;
mod session;
mod syllables;
mod ui;
mod media_cache;
mod media_store;

fn main() -> eframe::Result {
    platform::outlast_soft_rt_limit();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == plugin::scan::SUBCOMMAND || a == ofx::probe::SUBCOMMAND) {
        platform::attach_console();
    }
    if args.get(1).is_some_and(|a| a == plugin::scan::SUBCOMMAND || a == ofx::probe::SUBCOMMAND || a == ofx::remote::SUBCOMMAND) {
        ofx::remote::set_in_process();
    }
    if args.get(1).map(String::as_str) == Some(ofx::remote::SUBCOMMAND) {
        std::process::exit(ofx::remote::run_host());
    }
    #[cfg(unix)]
    if args.get(1).map(String::as_str) == Some(plugin::remote::SUBCOMMAND) {
        std::process::exit(plugin::remote::run_host());
    }
    if args.get(1).map(String::as_str) == Some(ofx::probe::SUBCOMMAND) {
        std::process::exit(ofx::probe::run(&args[2..]));
    }
    if args.get(1).map(String::as_str) == Some(plugin::scan::SUBCOMMAND) {
        std::process::exit(plugin::scan::run_subcommand(&args[2..]));
    }
    if args.get(1).map(String::as_str) == Some(plugin::offered::SUBCOMMAND) {
        std::process::exit(plugin::offered::run_subcommand(&args[2..]));
    }
    sandbox::restore();
    let options = eframe::NativeOptions {
        viewport: ui::title_bar::viewport(eframe::egui::ViewportBuilder::default())
            .with_title("mms")
            // Else egui's own takes the place of the one mms.app has.
            .with_icon(eframe::egui::IconData::default())
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([900.0, 560.0]),
        renderer: platform::RENDERER,
        // One frame queued at most, so what moves under the mouse keeps up with it.
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration { desired_maximum_frame_latency: Some(1), ..Default::default() },
        ..Default::default()
    };
    let path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    eframe::run_native(
        "mms",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc, path)))),
    )
}
