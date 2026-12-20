//! The Drum Machine's editor: its pads in a grid, the chosen pad's sound, and its patterns, one
//! row of steps per pad.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Ui, pos2, vec2};

use super::axis::{SongTime, Steps};
use super::synth_editor::{NO_SAMPLE, knob, load_row, value, waveform};
use super::widgets::{List, Table};
use super::{theme, widgets};
use crate::media_cache::MediaCache;
use crate::model::drum_machine::{self as dm, CHOKES, LEVELS, Kit, Source};
use crate::model::pattern::note_name;
use crate::model::{Track, Uid, drum, kick};
use crate::session::Session;

const PAD_W: f32 = 74.0;
const PAD_H: f32 = 44.0;
const ROW_H: f32 = 15.0;
const SAMPLE_H: f32 = 54.0;
const NAMES_W: f32 = 82.0;
/// Four pads sharing the lines between them.
const PADS_W: f32 = PAD_W * 4.0 - 3.0;
/// The pads and, beside them, the chosen one.
const WIDTH: f32 = 712.0;

fn source_color(source: Source) -> Color32 {
    match source {
        Source::Synth => theme::accent(),
        Source::Kick => theme::arm(),
        Source::Sample => theme::violet(),
    }
}

fn kit(track: &Track, device: Uid) -> Option<Kit> {
    track.devices.iter().find(|d| d.id == device).and_then(|d| d.kit.clone())
}

fn store(track: &mut Track, device: Uid, session: &mut Session, kit: Kit, label: &str) {
    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device)
        && d.kit.as_ref() != Some(&kit)
    {
        d.kit = Some(kit);
        session.action_label = Some(label.into());
    }
}

fn load_sample(track: &mut Track, device: Uid, pad: usize, path: std::path::PathBuf, kit: &mut Kit) {
    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device)
        && let Some(slot) = d.samples.get_mut(pad)
    {
        let mut media = crate::model::MediaRef::default();
        media.set_path(path);
        *slot = Some(media);
        kit.pads[pad].source = Source::Sample;
    }
}

/// The pads, four by four, the lowest note at the bottom left as on most drum machines.
fn pads(ui: &mut Ui, track: &mut Track, device: Uid, kit: &mut Kit, selected: &mut usize, session: &mut Session) {
    let mut order: Vec<usize> = (0..dm::PADS).collect();
    order.sort_by_key(|i| kit.pads[*i].note);
    let (area, _) = ui.allocate_exact_size(vec2(PADS_W, PAD_H * 4.0 - 3.0), Sense::hover());
    for (place, i) in order.into_iter().enumerate() {
        let (col, row) = (place % 4, 3 - place / 4);
        let rect = Rect::from_min_size(area.min + vec2(col as f32 * (PAD_W - 1.0), row as f32 * (PAD_H - 1.0)), vec2(PAD_W, PAD_H));
        let pad = &kit.pads[i];
        let response = ui.interact(rect, ui.id().with(("pad", i)), Sense::click());
        let color = source_color(pad.source);
        let on = *selected == i;
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, on, &pad.name));
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, if on { color.gamma_multiply(0.35) } else { theme::bg() });
        widgets::outline(&painter, rect);
        if on {
            painter.rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.right_bottom()), 0.0, color);
        }
        painter.text(rect.left_top() + vec2(5.0, 4.0), Align2::LEFT_TOP, &pad.name, FontId::proportional(10.5), theme::text());
        painter.text(rect.left_bottom() + vec2(5.0, -4.0), Align2::LEFT_BOTTOM, note_name(pad.note), FontId::monospace(9.0), theme::text_dim());
        let tag = match pad.source {
            Source::Synth => "SYN",
            Source::Kick => "KICK",
            Source::Sample => "SMP",
        };
        painter.text(rect.right_bottom() + vec2(-5.0, -4.0), Align2::RIGHT_BOTTOM, tag, FontId::proportional(8.5), color);
        if pad.choke > 0 {
            painter.text(rect.center_bottom() + vec2(0.0, -4.0), Align2::CENTER_BOTTOM, format!("ch {}", pad.choke), FontId::proportional(8.5), theme::text_dim());
        }
        if response.clicked() {
            *selected = i;
        }
        if response.double_clicked() && dm::source_device(pad.source).is_some() {
            session.pad_editors.insert((device, i));
        }
        let response = response.on_hover_text(format!("{} on {}: click to pick it, double-click to open its synth's editor, drop audio to sample it", pad.name, note_name(pad.note)));
        if let Some(path) = widgets::file_drop(&response, theme::violet()) {
            load_sample(track, device, i, path, kit);
            *selected = i;
            session.action_label = Some("Load Sample".into());
        }
    }
}

/// A parameter's name short enough for under a knob, its group saying the rest.
fn short(name: &str) -> &str {
    match name {
        "Sweep Time" => "Sw. Time",
        "Sweep Curve" => "Sw. Curve",
        "Overtone Level" => "Ring",
        "Noise Filter" => "Filter",
        "Drive Mode" => "Mode",
        "Click Type" => "Type",
        _ => ["Tone ", "Noise ", "Metal ", "Model ", "Click "].iter().find_map(|p| name.strip_prefix(p)).unwrap_or(name),
    }
}

/// How a source's knobs are grouped, by parameter index.
fn groups(source: Source) -> Vec<(&'static str, Vec<usize>)> {
    match source {
        Source::Synth => vec![
            ("Tone", vec![drum::TONE_LEVEL, drum::PITCH, drum::WAVE, drum::TONE_DECAY, drum::OVERTONE, drum::OVERTONE_LEVEL, drum::SWEEP, drum::SWEEP_TIME]),
            ("Noise", vec![drum::NOISE_LEVEL, drum::NOISE_TYPE, drum::NOISE_FILTER, drum::NOISE_CUTOFF, drum::NOISE_RESO, drum::NOISE_DECAY, drum::BURSTS, drum::BURST_GAP]),
            ("Metal", vec![drum::METAL_LEVEL, drum::METAL_TYPE, drum::METAL_PITCH, drum::METAL_TONE, drum::METAL_DECAY]),
            ("Model", vec![drum::MODEL_LEVEL, drum::MODEL_TYPE, drum::MODEL_PITCH, drum::MODEL_DECAY, drum::MODEL_DAMPING, drum::MODEL_POSITION, drum::MODEL_HARDNESS, drum::MODEL_TENSION, drum::MODEL_SNARES]),
            ("Click and output", vec![drum::CLICK_LEVEL, drum::CLICK_TONE, drum::TUNE, drum::LENGTH, drum::DRIVE, drum::GATE, drum::RELEASE, drum::VELOCITY, drum::OUTPUT]),
        ],
        Source::Kick => vec![
            ("Click", vec![kick::CLICK_TYPE, kick::CLICK_LEVEL, kick::CLICK_DECAY, kick::CLICK_TONE]),
            ("Body", vec![kick::SUB_LEVEL, kick::PITCH, kick::SWEEP, kick::SWEEP_TIME, kick::SWEEP_CURVE, kick::SHAPE]),
            ("Envelope", vec![kick::ATTACK, kick::HOLD, kick::DECAY, kick::CURVE]),
            ("Output", vec![kick::DRIVE_MODE, kick::DRIVE, kick::CRUSH, kick::TONE, kick::VELOCITY, kick::OUTPUT]),
        ],
        Source::Sample => vec![("Sample", vec![dm::sample::TUNE, dm::sample::START, dm::sample::DECAY, dm::sample::VELOCITY])],
    }
}

fn sound(table: &mut Table<'_>, track: &mut Track, device: Uid, kit: &mut Kit, pad: usize, session: &mut Session, media: &mut MediaCache) {
    let source = kit.pads[pad].source;
    let color = source_color(source);
    if source == Source::Sample {
        let sample = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.get(pad).cloned().flatten());
        let buffer = sample.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| media.audio(p));
        let (painter, graph) = table.graph("Sample", SAMPLE_H, Sense::hover());
        waveform(&painter, graph.rect, buffer.as_deref(), color.gamma_multiply(0.8), NO_SAMPLE);
        let loaded = load_row(table, "Load a sample for the pad", "An audio file for the pad to play, or drop one on it", sample.as_ref());
        if let Some(path) = widgets::file_drop(&graph, color).or(loaded) {
            load_sample(track, device, pad, path, kit);
            session.action_label = Some("Load Sample".into());
        }
    }
    let mut params = kit.pads[pad].params(source);
    let before = params.clone();
    for (title, indices) in groups(source) {
        table.heading(title);
        table.grid(indices.len(), |ui, k| {
            if let Some(p) = params.get_mut(indices[k]) {
                let name = p.name.clone();
                widgets::knob_labeled(ui, p, None, color, short(&name), &[], true).on_hover_text(name);
            }
        });
    }
    if params != before {
        kit.pads[pad].set_params(source, &params);
        session.action_label = Some("Edit Pad Sound".into());
    }
}

fn pad_panel(table: &mut Table<'_>, track: &mut Track, device: Uid, kit: &mut Kit, pad: usize, session: &mut Session, media: &mut MediaCache) {
    let color = source_color(kit.pads[pad].source);
    table.heading_with("Pad", |ui| {
        let mut name = kit.pads[pad].name.clone();
        if widgets::text_field(ui, &mut name, "Name").changed() {
            kit.pads[pad].name = name;
        }
    });
    table.row("Note", |ui| {
        widgets::readout_cell(ui, note_name(kit.pads[pad].note));
        if widgets::segment(ui, false, "−").on_hover_text("Play it a note lower").clicked() {
            kit.pads[pad].note = kit.pads[pad].note.saturating_sub(1);
        }
        if widgets::segment(ui, false, "+").on_hover_text("Play it a note higher").clicked() {
            kit.pads[pad].note = (kit.pads[pad].note + 1).min(127);
        }
    });
    if kit.pads.iter().enumerate().any(|(i, p)| i != pad && p.note == kit.pads[pad].note) {
        table.warning("Another pad has this note: the first one plays");
    } else if kit.patterns.iter().any(|p| p.note == kit.pads[pad].note) {
        table.warning("A pattern has this note too: the pad plays, not the pattern");
    }
    table.row("Plays", |ui| {
        let mut source = kit.pads[pad].source;
        for s in Source::ALL {
            if widgets::segment_in(ui, source == s, s.label(), source_color(s)).clicked() {
                source = s;
            }
        }
        kit.pads[pad].source = source;
    });
    if let Some(device_name) = dm::source_device(kit.pads[pad].source) {
        table.row("Sound", |ui| {
            let open = session.pad_editors.contains(&(device, pad));
            if widgets::segment(ui, open, "Editor").on_hover_text(format!("Open this pad's sound in the {device_name}'s editor")).clicked() {
                if open {
                    session.pad_editors.remove(&(device, pad));
                } else {
                    session.pad_editors.insert((device, pad));
                }
            }
            let response = widgets::segment(ui, false, "Presets…").on_hover_text(format!("Take one of the {device_name} presets as this pad's sound"));
            egui::Popup::menu(&response).id(response.id.with(("pad_sound", pad))).show(|ui| {
                widgets::long_list(ui, |ui| {
                    for preset in crate::presets::listed(device_name, crate::model::DeviceKind::Instrument).iter() {
                        if super::presets::row(ui, preset, kit.pads[pad].preset.as_deref()).clicked() {
                            kit.pads[pad].take_preset(preset);
                            // A kick's click is the pad's sample.
                            if kit.pads[pad].source == Source::Kick
                                && let Some(slot) = track.devices.iter_mut().find(|d| d.id == device).and_then(|d| d.samples.get_mut(pad))
                            {
                                *slot = preset.first_sample();
                            }
                            session.action_label = Some("Load Pad Sound".into());
                            missing_status(session, preset);
                            ui.close();
                        }
                    }
                });
            });
        });
    }
    table.row("Choke", |ui| {
        let mut choke = kit.pads[pad].choke;
        for (i, label) in CHOKES.iter().enumerate() {
            if widgets::segment_in(ui, choke as usize == i, *label, color).on_hover_text("A hit cuts off the other pads ringing in its group, as a closed hat does an open one").clicked() {
                choke = i as u8;
            }
        }
        kit.pads[pad].choke = choke;
    });
    let mix = [(dm::level(pad), "Level"), (dm::pan(pad), "Pan")];
    table.grid(mix.len(), |ui, k| knob(ui, track, device, mix[k].0, mix[k].1, color, session));
    sound(table, track, device, kit, pad, session, media);
}

/// The step of pattern `chosen` playing now, while Play holds it, swung as it plays.
fn playing_step(device: Uid, chosen: usize, steps: &Steps, session: &Session, tempo: f64) -> Option<usize> {
    let since = session.pattern_play_since.filter(|_| session.pattern_play == Some((device, chosen)))?;
    Some(steps.after(crate::model::seconds_to_beats(since.elapsed().as_secs_f64(), tempo)))
}

#[allow(clippy::too_many_arguments)]
fn patterns(table: &mut Table<'_>, track: &mut Track, device: Uid, kit: &mut Kit, chosen: &mut usize, session: &mut Session, time: &SongTime, tempo: f64) {
    let color = theme::clip_loop();
    table.heading_with("Patterns", |ui| {
        for (i, p) in kit.patterns.iter().enumerate() {
            let mark = if session.pattern_play == Some((device, i)) { "▶ " } else { "" };
            let label = format!("{mark}{} {}", i + 1, note_name(p.note));
            if widgets::segment_in(ui, *chosen == i, label, color).on_hover_text(format!("Pattern {}, played by {}", i + 1, note_name(p.note))).clicked() {
                *chosen = i;
            }
        }
        let full = kit.patterns.len() >= dm::PATTERNS;
        let room = if full { format!("A kit has at most {} patterns", dm::PATTERNS) } else { String::new() };
        if ui.add_enabled_ui(!full, |ui| widgets::segment(ui, false, "New")).inner.on_hover_text("An empty pattern, played by the lowest note no pad or pattern plays").on_disabled_hover_text(&room).clicked()
            && let Some(i) = kit.add_pattern(None)
        {
            *chosen = i;
            session.action_label = Some("New Pattern".into());
        }
        if !kit.patterns.is_empty() {
            if ui.add_enabled_ui(!full, |ui| widgets::segment(ui, false, "Duplicate")).inner.on_hover_text("A copy of this pattern, on a note of its own").on_disabled_hover_text(&room).clicked()
                && let Some(i) = kit.add_pattern(Some(*chosen))
            {
                *chosen = i;
                session.action_label = Some("Duplicate Pattern".into());
            }
            if widgets::segment(ui, false, "Delete").on_hover_text("Take this pattern out of the kit").clicked() {
                kit.patterns.remove(*chosen);
                if session.pattern_play.is_some_and(|(d, p)| d == device && p >= *chosen) {
                    session.pattern_play = None;
                }
                *chosen = chosen.saturating_sub(1);
                session.action_label = Some("Delete Pattern".into());
            }
        }
    });
    if kit.patterns.is_empty() {
        table.note("No patterns: New makes one.");
        return;
    }
    *chosen = (*chosen).min(kit.patterns.len() - 1);
    let playing = session.pattern_play == Some((device, *chosen));
    let p = &mut kit.patterns[*chosen];
    table.heading_with(&format!("Pattern {}", *chosen + 1), |ui| {
        let tip = format!("Play this pattern on {}, through the track's devices, as holding its note does", note_name(p.note));
        if widgets::segment_in(ui, playing, if playing { "⏹ Stop" } else { "▶ Play" }, color).on_hover_text(tip).clicked() {
            session.pattern_play = (!playing).then_some((device, *chosen));
            session.editor_focus = Some(device);
        }
        widgets::caption_cell(ui, format!("Played by {}", note_name(p.note)));
        if widgets::segment(ui, false, "−").on_hover_text("Played by a note lower").clicked() {
            p.note = p.note.saturating_sub(1);
        }
        if widgets::segment(ui, false, "+").on_hover_text("Played by a note higher").clicked() {
            p.note = (p.note + 1).min(127);
        }
        widgets::caption_cell(ui, "Length");
        let mut length = p.length;
        widgets::number_cell(ui, egui::DragValue::new(&mut length).range(1..=dm::MAX_STEPS).suffix(" steps").speed(0.2)).on_hover_text("Drag or type how many steps it plays before it starts again");
        for n in [8, 12, 16, 24, 32, 64] {
            if widgets::segment_in(ui, length == n, n.to_string(), color).on_hover_text(format!("{n} steps")).clicked() {
                length = n;
            }
        }
        if length != p.length {
            p.set_length(length);
            session.action_label = Some("Pattern Length".into());
        }
        if ui.add_enabled_ui(p.length * 2 <= dm::MAX_STEPS, |ui| widgets::segment(ui, false, "×2")).inner.on_hover_text("Twice as long, the steps there played again in the new half").clicked() {
            p.double();
            session.action_label = Some("Double Pattern".into());
        }
        if widgets::segment(ui, false, "Clear").on_hover_text("Every step of this pattern off").clicked() {
            p.steps = [[0; dm::MAX_STEPS]; dm::PADS];
        }
    });
    let timing = [(dm::RATE, "Rate"), (dm::FEEL, "Feel")];
    table.strip(timing.len(), |ui, k| knob(ui, track, device, timing[k].0, timing[k].1, color, session));
    let n = p.length;
    let (painter, response) = table.graph("Steps", dm::PADS as f32 * ROW_H, Sense::click());
    let rect = response.rect;
    let grid = Rect::from_min_max(pos2(rect.left() + NAMES_W, rect.top()), rect.max);
    let playhead = session.transport.playhead;
    let step_beats = crate::model::note_value(value(track, device, dm::RATE, playhead), value(track, device, dm::FEEL, playhead)).max(1e-3);
    let steps = Steps::new(time, playhead, grid.left(), grid.right(), n, step_beats);
    if let Some(step) = playing_step(device, *chosen, &steps, session, tempo) {
        painter.rect_filled(Rect::from_x_y_ranges(steps.x(step)..=steps.x(step + 1), rect.y_range()), 0.0, theme::text().gamma_multiply(0.08));
        table.ui().ctx().request_repaint();
    }
    // Rows from the highest note at the top, as in the piano roll.
    let mut order: Vec<usize> = (0..dm::PADS).collect();
    order.sort_by_key(|i| std::cmp::Reverse(kit.pads[*i].note));
    for (row, pad) in order.iter().enumerate() {
        let y = rect.top() + row as f32 * ROW_H;
        if row % 2 == 1 {
            painter.rect_filled(Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), ROW_H)), 0.0, Color32::from_black_alpha(40));
        }
        painter.text(pos2(rect.left() + 4.0, y + ROW_H * 0.5), Align2::LEFT_CENTER, &kit.pads[*pad].name, FontId::proportional(9.5), theme::text_dim());
        for step in 0..n {
            let level = p.steps[*pad][step] as usize % 4;
            if level > 0 {
                let cell = Rect::from_min_max(pos2(steps.x(step) + 1.0, y + 2.0), pos2(steps.x(step + 1) - 1.0, y + ROW_H - 2.0));
                painter.rect_filled(cell, 2.0, source_color(kit.pads[*pad].source).gamma_multiply(0.35 + 0.65 * LEVELS[level]));
            }
        }
    }
    steps.draw(&painter, grid);
    if response.clicked()
        && let Some(pos) = response.interact_pointer_pos().filter(|p| grid.contains(*p))
    {
        let step = steps.at(pos.x);
        let pad = order[(((pos.y - rect.top()) / ROW_H) as usize).min(dm::PADS - 1)];
        // Off, then normal, accent, soft and off again.
        let next = [2, 0, 3, 1];
        p.steps[pad][step] = next[p.steps[pad][step] as usize % 4];
    }
    table.note("Click a step: normal, accent, soft, off. Holding a pattern's note plays it from its first step, as Play and starting the song do.");
}

fn pattern_key(device: Uid) -> egui::Id {
    egui::Id::new(("drum_machine_pattern", device))
}

/// The pattern shown in the machine's editor, as last picked there: the kit may have fewer by now.
pub fn chosen_pattern(ctx: &egui::Context, device: Uid) -> usize {
    ctx.data(|d| d.get_temp(pattern_key(device))).unwrap_or(0)
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, media: &mut MediaCache, time: &SongTime, tempo: f64) {
    let Some(mut kit) = kit(track, device) else { return };
    table.set_width(WIDTH);
    let before = kit.clone();
    let pad_key = egui::Id::new(("drum_machine_pad", device));
    let ctx = table.ui().ctx().clone();
    let mut pad = ctx.data(|d| d.get_temp::<usize>(pad_key)).unwrap_or(0).min(dm::PADS - 1);
    let mut pattern = chosen_pattern(&ctx, device);
    table.blocks(2, |row| {
        let pads_block = row.block_of(PADS_W, |table| {
            table.heading("Pads");
            table.area(|ui| pads(ui, track, device, &mut kit, &mut pad, session));
            table.strip(1, |ui, _| knob(ui, track, device, dm::VOLUME, "Volume", theme::text_dim(), session));
        });
        // The chosen pad's block is as tall as the pads'; more than fits scrolls.
        let height = pads_block.rect.height();
        row.block(|table| List::new(("drum_machine_pad", device)).up_to(height).show(table, |table| pad_panel(table, track, device, &mut kit, pad, session, media)));
    });
    table.part(|table| patterns(table, track, device, &mut kit, &mut pattern, session, time, tempo));
    ctx.data_mut(|d| {
        d.insert_temp(pad_key, pad);
        d.insert_temp(pattern_key(device), pattern);
    });
    if kit != before {
        let label = session.action_label.clone().unwrap_or_else(|| "Edit Kit".into());
        store(track, device, session, kit, &label);
    }
}

/// Says which samples a preset just loaded names that aren't there.
pub fn missing_status(session: &mut Session, preset: &crate::presets::Preset) {
    let missing = preset.missing_samples();
    if !missing.is_empty() {
        let names: Vec<String> = missing.iter().map(|p| p.display().to_string()).collect();
        session.status = Some((format!("{}: samples not found: {}", preset.name, names.join(", ")), std::time::Instant::now()));
    }
}
