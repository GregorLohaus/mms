use std::path::PathBuf;

use eframe::egui::{self, Align2, Color32, FontId, Frame, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::devices::param_knob_labeled;
use super::theme;
use crate::media_cache::MediaCache;
use crate::model::{MediaRef, ParamTarget, Project, Track, Uid, poly};
use crate::session::{FileDrag, Session};

const OSC_W: f32 = 300.0;
const PREVIEW_H: f32 = 70.0;
const TABLE_H: f32 = 104.0;
fn osc_color(osc: usize) -> Color32 {
    [theme::accent(), theme::clip_loop(), theme::violet()][osc % 3]
}

pub(super) fn value(track: &Track, device: Uid, index: usize, playhead: f64) -> f32 {
    let target = ParamTarget::Device { device, param: index };
    let Some(p) = track.param(target) else { return 0.0 };
    p.denormalize(track.automated_value(target, playhead).unwrap_or(p.value))
}

pub(super) fn knob(ui: &mut Ui, track: &mut Track, device: Uid, index: usize, label: &str, color: Color32, session: &mut Session) {
    param_knob_labeled(ui, track, ParamTarget::Device { device, param: index }, color, session, label);
}

pub(super) fn choice(ui: &mut Ui, track: &mut Track, device: Uid, index: usize, labels: &[&str], color: Color32) -> bool {
    let Some(param) = track.param_mut(ParamTarget::Device { device, param: index }) else { return false };
    let current = param.denormalize(param.value).round() as usize;
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (i, label) in labels.iter().enumerate() {
            let on = current == i;
            let text = RichText::new(*label).size(10.5).color(if on { theme::bg() } else { theme::text_dim() });
            let button = egui::Button::new(text).fill(if on { color } else { theme::header() }).corner_radius(3.0).min_size(vec2(0.0, 18.0));
            if ui.add(button).clicked() && !on {
                param.value = param.normalize(i as f32);
                changed = true;
            }
        }
    });
    changed
}

pub(super) fn toggle(ui: &mut Ui, track: &mut Track, device: Uid, index: usize, label: &str, color: Color32) {
    let Some(param) = track.param_mut(ParamTarget::Device { device, param: index }) else { return };
    let mut on = param.value >= 0.5;
    if super::widgets::chip(ui, &mut on, label, color).changed() {
        param.value = if on { 1.0 } else { 0.0 };
    }
}

fn line(painter: &egui::Painter, rect: Rect, values: &[f32], stroke: Stroke) {
    let n = values.len().max(2);
    let points: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| pos2(rect.left() + i as f32 / (n - 1) as f32 * rect.width(), rect.center().y - v.clamp(-1.0, 1.0) * rect.height() * 0.42))
        .collect();
    painter.add(Shape::line(points, stroke));
}

fn wave_preview(painter: &egui::Painter, rect: Rect, mode: usize, wave: usize, table: usize, position: f32, color: Color32) {
    painter.line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0_f32, theme::grid_beat()));
    line(painter, rect.shrink2(vec2(10.0, 6.0)), &crate::audio::synth::preview(mode, wave, table, position, 160), Stroke::new(1.8_f32, color));
}

fn sample_preview(painter: &egui::Painter, rect: Rect, buffer: Option<&crate::audio_data::AudioBuffer>, start: f32, color: Color32) {
    let Some(b) = buffer else {
        painter.text(rect.center(), Align2::CENTER_CENTER, "Drop a sample here or load one", FontId::proportional(11.0), theme::text_dim());
        return;
    };
    let len = b.len() as f64;
    let mid = rect.center().y;
    for x in 0..rect.width() as usize {
        let a = x as f64 / rect.width() as f64 * len;
        let e = (x + 1) as f64 / rect.width() as f64 * len;
        if let Some([lo, hi]) = b.range(a, e) {
            let px = rect.left() + x as f32 + 0.5;
            painter.line_segment([pos2(px, mid - hi * rect.height() * 0.45), pos2(px, mid - lo * rect.height() * 0.45)], Stroke::new(1.0_f32, color.gamma_multiply(0.8)));
        }
    }
    let x = rect.left() + start * rect.width();
    painter.rect_filled(Rect::from_min_max(rect.min, pos2(x, rect.bottom())), 0.0, Color32::from_black_alpha(120));
    painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.5_f32, theme::select()));
}

fn envelope(painter: &egui::Painter, rect: Rect, a: f32, d: f32, s: f32, r: f32, color: Color32) {
    let t = |ms: f32| (ms.max(0.0) / 4000.0).sqrt();
    let total = t(a) + t(d) + 0.35 + t(r);
    let x = |u: f32| rect.left() + u / total * rect.width();
    let y = |v: f32| rect.bottom() - v * rect.height();
    let (xa, xd) = (x(t(a)), x(t(a) + t(d)));
    let xs = x(t(a) + t(d) + 0.35);
    let points = vec![pos2(rect.left(), y(0.0)), pos2(xa, y(1.0)), pos2(xd, y(s)), pos2(xs, y(s)), pos2(rect.right(), y(0.0))];
    painter.add(Shape::convex_polygon(vec![pos2(rect.left(), rect.bottom()), pos2(xa, y(1.0)), pos2(xd, y(s)), pos2(xs, y(s)), pos2(rect.right(), rect.bottom())], color.gamma_multiply(0.12), Stroke::NONE));
    painter.add(Shape::line(points.clone(), Stroke::new(1.6_f32, color)));
    for p in &points[1..4] {
        painter.circle_filled(*p, 2.5, color);
    }
}

pub(super) fn panel(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) -> egui::Response {
    Frame::new()
        .fill(theme::panel_dark())
        .stroke(Stroke::new(1.0_f32, theme::separator()))
        .corner_radius(0.0)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(width);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                add(ui);
            });
        })
        .response
}

/// A card that grows to the tallest card sharing its `row`, so a row of cards lines up. egui lays out in
/// one pass, so each card records its natural height and the row uses last pass's tallest.
pub(super) fn row_panel(ui: &mut Ui, width: f32, row: egui::Id, add: impl FnOnce(&mut Ui)) -> egui::Response {
    let pass = ui.ctx().cumulative_pass_nr();
    let (mut seen, mut tallest, mut settled) = ui.data(|d| d.get_temp::<(u64, f32, f32)>(row)).unwrap_or((pass, 0.0, 0.0));
    if seen != pass {
        if (settled - tallest).abs() > 0.5 {
            ui.ctx().request_repaint();
        }
        (seen, settled, tallest) = (pass, tallest, 0.0);
    }
    let response = Frame::new()
        .fill(theme::panel_dark())
        .stroke(Stroke::new(1.0_f32, theme::separator()))
        .corner_radius(0.0)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(width);
            let natural = ui
                .vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    add(ui);
                })
                .response
                .rect
                .height();
            tallest = tallest.max(natural);
            ui.set_min_height(settled);
        })
        .response;
    ui.data_mut(|d| d.insert_temp(row, (seen, tallest, settled)));
    response
}

fn load_sample(track: &mut Track, device: Uid, osc: usize, path: PathBuf) {
    let Some(d) = track.devices.iter_mut().find(|d| d.id == device) else { return };
    if d.samples.len() < poly::OSC_COUNT {
        d.samples.resize(poly::OSC_COUNT, None);
    }
    let mut media = MediaRef::default();
    media.set_path(path);
    d.samples[osc] = Some(media);
    let mode = poly::osc(osc, poly::MODE);
    let from_sample = d.params.get(poly::table_from_sample(osc)).is_some_and(|p| p.value >= 0.5);
    let wavetable = d.params.get(mode).is_some_and(|p| p.denormalize(p.value).round() == 1.0);
    if let Some(p) = d.params.get_mut(mode)
        && !(wavetable && from_sample)
    {
        p.value = p.normalize(2.0);
    }
    if let Some(p) = d.params.get_mut(poly::osc(osc, poly::ON)) {
        p.value = 1.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn oscillator(ui: &mut Ui, track: &mut Track, device: Uid, osc: usize, session: &mut Session, media: &mut MediaCache) {
    let color = osc_color(osc);
    let playhead = session.transport.playhead;
    let v = |track: &Track, field: usize| value(track, device, poly::osc(osc, field), playhead);
    let response = row_panel(ui, OSC_W, egui::Id::new(("poly_row", device, 0)), |ui| {
        ui.horizontal(|ui| {
            toggle(ui, track, device, poly::osc(osc, poly::ON), "I", color);
            ui.label(RichText::new(format!("OSC {}", osc + 1)).strong().size(12.0).color(theme::text()));
            ui.add_space(ui.available_width() - 178.0);
            choice(ui, track, device, poly::osc(osc, poly::MODE), &poly::MODES, color);
        });
        let on = v(track, poly::ON) >= 0.5;
        let mode = v(track, poly::MODE).round() as usize;
        let height = if mode == 1 { TABLE_H } else { PREVIEW_H };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::bg());
        let shade = if on { color } else { color.gamma_multiply(0.35) };
        let sample = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.get(osc).cloned().flatten());
        let buffer = sample.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| media.audio(p));
        let from_sample = value(track, device, poly::table_from_sample(osc), playhead) >= 0.5;
        match mode {
            2 => sample_preview(&painter, rect.shrink(4.0), buffer.as_deref(), v(track, poly::POSITION) / 100.0, shade),
            1 => {
                let table = match (&buffer, from_sample) {
                    (Some(b), true) => Some(crate::audio::synth::ensure_sample_table(b)),
                    (None, true) => None,
                    (_, false) => None,
                };
                let frames = match &table {
                    Some(t) => crate::audio::synth::table_frames(t, t.frames(), 128),
                    None if from_sample => Vec::new(),
                    None => crate::audio::synth::table_frames(&crate::audio::synth::tables().tables[(v(track, poly::TABLE).round() as usize).min(5)], 16, 128),
                };
                if frames.is_empty() {
                    painter.text(rect.center(), Align2::CENTER_CENTER, "Drop a sample here or load one to build a wavetable", FontId::proportional(11.0), theme::text_dim());
                } else {
                    super::wavetable::paint(&painter, rect.shrink(2.0), frames, v(track, poly::POSITION) / 100.0, shade);
                }
            }
            _ => wave_preview(&painter, rect, mode, v(track, poly::WAVE).round() as usize, v(track, poly::TABLE).round() as usize, v(track, poly::POSITION) / 100.0, shade),
        }
        ui.add_space(4.0);
        match mode {
            0 => {
                choice(ui, track, device, poly::osc(osc, poly::WAVE), &poly::WAVES, color);
            }
            1 => {
                let mut pick: Option<Option<usize>> = None;
                let table = v(track, poly::TABLE).round() as usize;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
                    for (i, label) in poly::TABLES.iter().enumerate().map(|(i, l)| (Some(i), *l)).chain([(None, "Sample")]) {
                        let on = if from_sample { i.is_none() } else { i == Some(table) };
                        let text = RichText::new(label).size(10.5).color(if on { theme::bg() } else { theme::text_dim() });
                        let button = egui::Button::new(text).fill(if on { color } else { theme::header() }).corner_radius(3.0).min_size(vec2(0.0, 18.0));
                        if ui.add(button).on_hover_text(if i.is_none() { "Build the wavetable from this oscillator's sample" } else { "" }).clicked() && !on {
                            pick = Some(i);
                        }
                    }
                });
                if let Some(pick) = pick
                    && let Some(d) = track.devices.iter_mut().find(|d| d.id == device)
                {
                    if let Some(i) = pick
                        && let Some(p) = d.params.get_mut(poly::osc(osc, poly::TABLE))
                    {
                        p.value = p.normalize(i as f32);
                    }
                    if let Some(p) = d.params.get_mut(poly::table_from_sample(osc)) {
                        p.value = if pick.is_none() { 1.0 } else { 0.0 };
                    }
                }
                if from_sample {
                    ui.horizontal(|ui| {
                        if ui.small_button("Load…").clicked()
                            && let Some(path) = rfd::FileDialog::new().add_filter("Audio", &["wav", "flac", "mp3", "ogg", "aif", "aiff", "m4a"]).set_title("Load sample for the wavetable").pick_file()
                        {
                            load_sample(track, device, osc, path);
                            session.action_label = Some("Load Sample".into());
                        }
                        let name = sample.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| p.file_name()).map_or("No sample".to_string(), |n| n.to_string_lossy().into_owned());
                        ui.add(egui::Label::new(RichText::new(name).size(11.0).color(theme::text_dim())).truncate());
                    });
                }
            }
            _ => {
                ui.horizontal(|ui| {
                    if ui.small_button("Load…").clicked()
                        && let Some(path) = rfd::FileDialog::new().add_filter("Audio", &["wav", "flac", "mp3", "ogg", "aif", "aiff", "m4a"]).set_title("Load sample").pick_file()
                    {
                        load_sample(track, device, osc, path);
                        session.action_label = Some("Load Sample".into());
                    }
                    let name = sample.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| p.file_name()).map_or("No sample".to_string(), |n| n.to_string_lossy().into_owned());
                    ui.add(egui::Label::new(RichText::new(name).size(11.0).color(theme::text_dim())).truncate());
                });
            }
        }
        ui.add_space(2.0);
        let wave = v(track, poly::WAVE).round() as usize;
        let position = match mode {
            0 if wave == 4 => Some("Width"),
            0 => None,
            1 => Some("Position"),
            _ => Some("Start"),
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
            if let Some(label) = position {
                knob(ui, track, device, poly::osc(osc, poly::POSITION), label, color, session);
            }
            for (field, label) in [(poly::OCTAVE, "Octave"), (poly::SEMI, "Semi"), (poly::FINE, "Fine"), (poly::LEVEL, "Level"), (poly::PAN, "Pan"), (poly::UNISON, "Unison"), (poly::DETUNE, "Detune")] {
                knob(ui, track, device, poly::osc(osc, field), label, color, session);
            }
            if mode == 2 {
                knob(ui, track, device, poly::osc(osc, poly::ROOT), "Root", color, session);
            }
        });
        if mode == 2 {
            ui.horizontal(|ui| {
                toggle(ui, track, device, poly::osc(osc, poly::LOOP), "⟲", color);
                ui.label(RichText::new("Loop").size(10.5).color(theme::text_dim()));
            });
        }
    });
    if response.dnd_hover_payload::<FileDrag>().is_some() {
        ui.painter().rect_stroke(response.rect, 0.0, Stroke::new(2.0_f32, color), egui::StrokeKind::Inside);
    }
    if let Some(file) = response.dnd_release_payload::<FileDrag>() {
        load_sample(track, device, osc, file.0.clone());
        session.action_label = Some("Load Sample".into());
    }
}

pub fn has_editor(device: &crate::model::Device) -> bool {
    device.plugin.is_none() && matches!(device.name.as_str(), "Polysynth" | "Kick Synth" | "Ducker" | "EQ" | "Compressor" | "Multiband" | "Delay" | "Reverb")
}

fn polysynth_body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, media: &mut MediaCache) {
    let playhead = session.transport.playhead;
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    ui.horizontal_top(|ui| {
        for osc in 0..poly::OSC_COUNT {
            oscillator(ui, track, device, osc, session, media);
        }
    });
    ui.horizontal_top(|ui| {
        let filter = theme::accent();
        row_panel(ui, OSC_W, egui::Id::new(("poly_row", device, 1)), |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("FILTER").strong().size(12.0).color(theme::text()));
                ui.add_space(ui.available_width() - 196.0);
                choice(ui, track, device, poly::FILTER, &poly::FILTERS, filter);
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, label) in [(poly::CUTOFF, "Cutoff"), (poly::RESONANCE, "Reso"), (poly::KEY_TRACK, "Key Track"), (poly::FILTER_ENV, "Env Amt")] {
                    knob(ui, track, device, i, label, filter, session);
                }
            });
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
            ui.painter().rect_filled(rect, 0.0, theme::bg());
            let get = |i| value(track, device, i, playhead);
            envelope(&ui.painter_at(rect), rect.shrink(5.0), get(poly::F_ATTACK), get(poly::F_DECAY), get(poly::F_SUSTAIN) / 100.0, get(poly::F_RELEASE), filter);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, label) in [(poly::F_ATTACK, "Attack"), (poly::F_DECAY, "Decay"), (poly::F_SUSTAIN, "Sustain"), (poly::F_RELEASE, "Release")] {
                    knob(ui, track, device, i, label, filter, session);
                }
            });
        });
        let amp = theme::solo();
        row_panel(ui, OSC_W, egui::Id::new(("poly_row", device, 1)), |ui| {
            ui.label(RichText::new("AMP ENVELOPE").strong().size(12.0).color(theme::text()));
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
            ui.painter().rect_filled(rect, 0.0, theme::bg());
            let get = |i| value(track, device, i, playhead);
            envelope(&ui.painter_at(rect), rect.shrink(6.0), get(poly::ATTACK), get(poly::DECAY), get(poly::SUSTAIN) / 100.0, get(poly::RELEASE), amp);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, label) in [(poly::ATTACK, "Attack"), (poly::DECAY, "Decay"), (poly::SUSTAIN, "Sustain"), (poly::RELEASE, "Release")] {
                    knob(ui, track, device, i, label, amp, session);
                }
            });
        });
        let out = theme::text_dim();
        row_panel(ui, OSC_W, egui::Id::new(("poly_row", device, 1)), |ui| {
            ui.label(RichText::new("OUTPUT").strong().size(12.0).color(theme::text()));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, label) in [(poly::VOLUME, "Volume"), (poly::VELOCITY, "Velocity"), (poly::GLIDE, "Glide")] {
                    knob(ui, track, device, i, label, out, session);
                }
            });
            ui.label(RichText::new("Right-click a knob to automate it. Drop audio files from the browser onto an oscillator to sample them.").size(10.5).color(theme::text_dim()));
        });
    });
}

/// A slim header for device windows: fold arrow, title and close button. The window moves by
/// dragging anywhere that isn't a control. Returns true when closed.
pub(super) fn window_header(ui: &mut Ui, title: &str, collapsed: &mut bool, midi: bool) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let arrow = if *collapsed { "⏵" } else { "⏷" };
        if ui.add(egui::Button::new(RichText::new(arrow).size(10.0).color(theme::text_dim())).frame(false)).on_hover_text(if *collapsed { "Expand" } else { "Collapse" }).clicked() {
            *collapsed = !*collapsed;
        }
        ui.label(RichText::new(title).size(11.5).strong().color(theme::text()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            close = ui.add(egui::Button::new(RichText::new("×").size(13.0).color(theme::text_dim())).frame(false)).on_hover_text("Close").clicked();
            let (color, tip) = if midi { (theme::accent(), "Live MIDI plays this device") } else { (theme::text_dim().gamma_multiply(0.5), "Click the window to play this device from MIDI") };
            ui.label(RichText::new("MIDI").size(9.5).strong().color(color)).on_hover_text(tip);
        });
    });
    if !*collapsed {
        ui.add_space(2.0);
    }
    close
}

pub fn show(ctx: &egui::Context, project: &mut Project, session: &mut Session, media: &mut MediaCache) {
    let open: Vec<Uid> = session.synth_editors.iter().copied().collect();
    for device in open {
        let found = project.tracks.iter().enumerate().find_map(|(i, t)| t.devices.iter().find(|d| d.id == device && has_editor(d)).map(|d| (i, d.name.clone())));
        let Some((index, name)) = found else {
            session.synth_editors.remove(&device);
            continue;
        };
        let mut keep = true;
        let title = format!("{name} · {}", project.tracks[index].name);
        let sources: Vec<(Uid, String)> = project.tracks.iter().enumerate().filter(|(i, _)| *i != index).map(|(_, t)| (t.id, t.name.clone())).collect();
        let frame = Frame::window(&ctx.style()).corner_radius(0.0).inner_margin(Margin::symmetric(8, 6));
        egui::Window::new(&title)
            .id(egui::Id::new(("synth_editor", device)))
            .title_bar(false)
            .resizable(false)
            .frame(frame)
            .default_pos(ctx.content_rect().center() - vec2(470.0, 260.0))
            .show(ctx, |ui| {
                let folded = egui::Id::new(("synth_editor_folded", device));
                let mut collapsed = ui.data(|d| d.get_temp::<bool>(folded)).unwrap_or(false);
                if window_header(ui, &title, &mut collapsed, session.midi_device == Some(device)) {
                    keep = false;
                }
                if ui.rect_contains_pointer(ui.max_rect()) && ui.input(|i| i.pointer.any_pressed()) {
                    session.editor_focus = Some(device);
                }
                ui.data_mut(|d| d.insert_temp(folded, collapsed));
                if collapsed {
                    return;
                }
                let track = &mut project.tracks[index];
                match name.as_str() {
                    "Kick Synth" => super::kick_editor::body(ui, track, device, session, media),
                    "Ducker" => super::duck_editor::body(ui, track, device, session, &sources),
                    "EQ" | "Compressor" | "Multiband" | "Delay" | "Reverb" => super::fx_editor::body(ui, track, device, session, &name),
                    _ => polysynth_body(ui, track, device, session, media),
                }
            });
        if !keep {
            session.synth_editors.remove(&device);
        }
    }
}
