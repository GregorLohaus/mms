use std::path::PathBuf;

use eframe::egui::{self, Align2, Color32, FontId, Frame, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::devices::param_knob_labeled;
use super::theme;
use super::widgets::{Form, block_in_row};
use crate::media_cache::MediaCache;
use crate::model::{ParamTarget, Project, Track, Uid, poly};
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
    p.denormalize(track.live_value(target, playhead).unwrap_or(p.value))
}

pub(super) fn knob(ui: &mut Ui, track: &mut Track, device: Uid, index: usize, label: &str, color: Color32, session: &mut Session) {
    param_knob_labeled(ui, track, ParamTarget::Device { device, param: index }, color, session, label);
}

pub(super) fn choice(ui: &mut Ui, track: &mut Track, device: Uid, index: usize, labels: &[&str], color: Color32) -> bool {
    let Some(param) = track.param_mut(ParamTarget::Device { device, param: index }) else { return false };
    let current = param.denormalize(param.value).round() as usize;
    let mut changed = false;
    super::widgets::segments(ui, |ui| {
        for (i, label) in labels.iter().enumerate() {
            let on = current == i;
            if super::widgets::segment_in(ui, on, RichText::new(*label).size(10.5), color).clicked() && !on {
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

#[allow(clippy::too_many_arguments)]
fn wave_preview(painter: &egui::Painter, rect: Rect, mode: usize, wave: usize, table: usize, position: f32, warp: (usize, f32), color: Color32) {
    painter.line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0_f32, theme::grid_beat()));
    line(painter, rect.shrink2(vec2(10.0, 6.0)), &crate::audio::synth::preview(mode, wave, table, position, warp, 160), Stroke::new(1.8_f32, color));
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

/// A row loading a sample into oscillator `osc`, with the name of the one it has.
fn load_row(form: &mut Form<'_>, track: &mut Track, device: Uid, osc: usize, session: &mut Session, sample: Option<&crate::model::MediaRef>, title: &str) {
    form.line(|ui| {
        if super::widgets::segment(ui, false, "Load…").clicked()
            && let Some(path) = rfd::FileDialog::new().add_filter("Audio", &["wav", "flac", "mp3", "ogg", "aif", "aiff", "m4a"]).set_title(title).pick_file()
        {
            load_sample(track, device, osc, path);
            session.action_label = Some("Load Sample".into());
        }
        let name = sample.and_then(|m| m.path.as_deref()).and_then(|p| p.file_name()).map_or("No sample".to_string(), |n| n.to_string_lossy().into_owned());
        ui.add_space(8.0);
        ui.add(egui::Label::new(RichText::new(name).size(11.0).color(theme::text_dim())).truncate());
    });
}

fn load_sample(track: &mut Track, device: Uid, osc: usize, path: PathBuf) {
    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
        d.load_oscillator_sample(osc, path);
    }
}

#[allow(clippy::too_many_arguments)]
fn oscillator(ui: &mut Ui, track: &mut Track, device: Uid, osc: usize, session: &mut Session, media: &mut MediaCache) {
    let color = osc_color(osc);
    let playhead = session.transport.playhead;
    let v = |track: &Track, field: usize| value(track, device, poly::osc(osc, field), playhead);
    let response = block_in_row(ui, OSC_W, egui::Id::new(("poly_row", device, 0)), |form| {
        form.heading_with(&format!("Osc {}", osc + 1), |ui| {
            toggle(ui, track, device, poly::osc(osc, poly::ON), "I", color);
        });
        form.line(|ui| {
            choice(ui, track, device, poly::osc(osc, poly::MODE), &poly::MODES, color);
        });
        let on = v(track, poly::ON) >= 0.5;
        let mode = v(track, poly::MODE).round() as usize;
        let sample = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.get(osc).cloned().flatten());
        let buffer = sample.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| media.audio(p));
        let from_sample = v(track, poly::TABLE).round() as usize == poly::SAMPLE_TABLE;
        form.area(|ui| {
            let height = if mode == 1 { TABLE_H } else { PREVIEW_H };
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme::bg());
            let shade = if on { color } else { color.gamma_multiply(0.35) };
            match mode {
                poly::SAMPLE | poly::GRANULAR => sample_preview(&painter, rect.shrink(4.0), buffer.as_deref(), v(track, poly::POSITION) / 100.0, shade),
                1 => {
                    let frames = match buffer.as_ref().filter(|_| from_sample) {
                        Some(b) => {
                            let t = crate::audio::synth::ensure_sample_table(b);
                            crate::audio::synth::table_frames(&t, t.frames(), 128)
                        }
                        None => crate::audio::synth::tables().tables.get(v(track, poly::TABLE).round() as usize).map_or_else(Vec::new, |t| crate::audio::synth::table_frames(t, 16, 128)),
                    };
                    if frames.is_empty() {
                        painter.text(rect.center(), Align2::CENTER_CENTER, "Drop a sample here or load one to build a wavetable", FontId::proportional(11.0), theme::text_dim());
                    } else {
                        super::wavetable::paint(&painter, rect.shrink(2.0), frames, v(track, poly::POSITION) / 100.0, shade);
                    }
                }
                _ => wave_preview(&painter, rect, mode, v(track, poly::WAVE).round() as usize, v(track, poly::TABLE).round() as usize, v(track, poly::POSITION) / 100.0, (v(track, poly::WARP).round() as usize, v(track, poly::WARP_AMOUNT) / 100.0), shade),
            }
        });
        match mode {
            0 => {
                form.line(|ui| {
                    choice(ui, track, device, poly::osc(osc, poly::WAVE), &poly::WAVES, color);
                });
            }
            1 => {
                form.line(|ui| {
                    choice(ui, track, device, poly::osc(osc, poly::TABLE), &poly::TABLES, color);
                });
                if from_sample {
                    load_row(form, track, device, osc, session, sample.as_ref(), "Load sample for the wavetable");
                }
            }
            _ => load_row(form, track, device, osc, session, sample.as_ref(), "Load sample"),
        }
        let wave = v(track, poly::WAVE).round() as usize;
        let position = match mode {
            0 if wave == 4 => Some("Width"),
            0 => None,
            poly::SAMPLE => Some("Start"),
            _ => Some("Position"),
        };
        let mut knobs: Vec<(usize, &str)> = position.map(|label| (poly::POSITION, label)).into_iter().collect();
        knobs.extend([(poly::OCTAVE, "Octave"), (poly::SEMI, "Semi"), (poly::FINE, "Fine"), (poly::LEVEL, "Level"), (poly::PAN, "Pan"), (poly::UNISON, "Unison"), (poly::DETUNE, "Detune")]);
        if mode == poly::SAMPLE || mode == poly::GRANULAR {
            knobs.push((poly::ROOT, "Root"));
        }
        form.grid(knobs.len(), |ui, k| knob(ui, track, device, poly::osc(osc, knobs[k].0), knobs[k].1, color, session));
        if mode == poly::GRANULAR {
            form.heading("Grains");
            let grains = [(poly::GRAIN_SIZE, "Size"), (poly::GRAIN_DENSITY, "Density"), (poly::GRAIN_SPRAY, "Spray"), (poly::GRAIN_SCAN, "Scan"), (poly::GRAIN_JITTER, "Jitter")];
            form.grid(grains.len(), |ui, k| knob(ui, track, device, poly::osc(osc, grains[k].0), grains[k].1, color, session));
        }
        if mode < poly::SAMPLE {
            // Warps reshape a Classic or Wavetable wave; FM and Sync take another oscillator.
            form.heading("Warp");
            form.line(|ui| {
                choice(ui, track, device, poly::osc(osc, poly::WARP), &poly::WARPS, color);
            });
            let warp = v(track, poly::WARP).round() as usize;
            if warp > 0 {
                form.grid(1, |ui, _| knob(ui, track, device, poly::osc(osc, poly::WARP_AMOUNT), "Amount", color, session));
                if warp == 1 || warp == 2 {
                    form.row(if warp == 1 { "Modulated by" } else { "Synced to" }, |ui| {
                        choice(ui, track, device, poly::osc(osc, poly::WARP_SOURCE), &poly::SOURCES, color);
                    });
                }
            }
        }
        if mode == poly::SAMPLE {
            form.row("Loop", |ui| toggle(ui, track, device, poly::osc(osc, poly::LOOP), "⟲", color));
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
    device.plugin.is_none() && matches!(device.name.as_str(), "Polysynth" | "Kick Synth" | "Drum Synth" | "Drum Machine" | "Acid Synth" | "Ducker" | "EQ" | "Compressor" | "Multiband" | "Distortion" | "Delay" | "Reverb" | "Time")
}

fn polysynth_body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, media: &mut MediaCache) {
    let playhead = session.transport.playhead;
    ui.horizontal_top(|ui| {
        for osc in 0..poly::OSC_COUNT {
            oscillator(ui, track, device, osc, session, media);
        }
    });
    let row = egui::Id::new(("poly_row", device, 1));
    ui.horizontal_top(|ui| {
        let filter = theme::accent();
        block_in_row(ui, OSC_W, row, |form| {
            form.heading_with("Filter", |ui| {
                choice(ui, track, device, poly::FILTER, &poly::FILTERS, filter);
            });
            let knobs = [(poly::CUTOFF, "Cutoff"), (poly::RESONANCE, "Reso"), (poly::KEY_TRACK, "Key Track"), (poly::FILTER_ENV, "Env Amt")];
            form.grid(knobs.len(), |ui, k| knob(ui, track, device, knobs[k].0, knobs[k].1, filter, session));
            form.area(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
                ui.painter().rect_filled(rect, 0.0, theme::bg());
                let get = |i| value(track, device, i, playhead);
                envelope(&ui.painter_at(rect), rect.shrink(5.0), get(poly::F_ATTACK), get(poly::F_DECAY), get(poly::F_SUSTAIN) / 100.0, get(poly::F_RELEASE), filter);
            });
            let knobs = [(poly::F_ATTACK, "Attack"), (poly::F_DECAY, "Decay"), (poly::F_SUSTAIN, "Sustain"), (poly::F_RELEASE, "Release")];
            form.grid(knobs.len(), |ui, k| knob(ui, track, device, knobs[k].0, knobs[k].1, filter, session));
        });
        let amp = theme::solo();
        block_in_row(ui, OSC_W, row, |form| {
            form.heading("Amp envelope");
            form.area(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
                ui.painter().rect_filled(rect, 0.0, theme::bg());
                let get = |i| value(track, device, i, playhead);
                envelope(&ui.painter_at(rect), rect.shrink(6.0), get(poly::ATTACK), get(poly::DECAY), get(poly::SUSTAIN) / 100.0, get(poly::RELEASE), amp);
            });
            let knobs = [(poly::ATTACK, "Attack"), (poly::DECAY, "Decay"), (poly::SUSTAIN, "Sustain"), (poly::RELEASE, "Release")];
            form.grid(knobs.len(), |ui, k| knob(ui, track, device, knobs[k].0, knobs[k].1, amp, session));
        });
        let out = theme::text_dim();
        block_in_row(ui, OSC_W, row, |form| {
            form.heading("Output");
            let knobs = [(poly::VOLUME, "Volume"), (poly::VELOCITY, "Velocity"), (poly::GLIDE, "Glide")];
            form.grid(knobs.len(), |ui, k| knob(ui, track, device, knobs[k].0, knobs[k].1, out, session));
            form.heading("Chorus");
            let knobs = [(poly::CHORUS, "Amount"), (poly::CHORUS_RATE, "Rate")];
            form.grid(knobs.len(), |ui, k| knob(ui, track, device, knobs[k].0, knobs[k].1, out, session));
            // How much each note's pressure and timbre (CC 74) move it, from an MPE controller or
            // the curves drawn over the notes in the note editor.
            for (source, knobs) in [
                ("MPE pressure", &[(poly::PRESSURE_VOLUME, "Volume"), (poly::PRESSURE_CUTOFF, "Cutoff")][..]),
                ("MPE timbre", &[(poly::TIMBRE_CUTOFF, "Cutoff"), (poly::TIMBRE_POSITION, "Position"), (poly::TIMBRE_WARP, "Warp")][..]),
            ] {
                form.heading(source);
                form.grid(knobs.len(), |ui, k| knob(ui, track, device, knobs[k].0, knobs[k].1, out, session));
            }
            form.paragraph(RichText::new("Right-click a knob to automate it. Drop audio files from the browser onto an oscillator to sample them.").size(10.5).color(theme::text_dim()));
        });
    });
}

/// An editor window's header, inside the window's margin above the blocks that go edge to edge.
fn header(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> bool) -> bool {
    Frame::new().inner_margin(ui.style().spacing.window_margin).show(ui, add).inner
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
        let midi = session.midi_device == Some(device);
        egui::Window::new(&title)
            .id(egui::Id::new(("synth_editor", device)))
            .title_bar(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - vec2(470.0, 260.0))
            .frame(Frame::window(&ctx.style()).inner_margin(0))
            .show(ctx, |ui| {
                let folded = egui::Id::new(("synth_editor_folded", device));
                let mut collapsed = ui.data(|d| d.get_temp::<bool>(folded)).unwrap_or(false);
                let close = header(ui, |ui| {
                    super::window::header(ui, &title, Some(&mut collapsed), |ui| {
                        let (color, tip) = if midi { (theme::accent(), "Live MIDI plays this device") } else { (theme::text_dim().gamma_multiply(0.5), "Click the window to play this device from MIDI") };
                        ui.label(RichText::new("MIDI").size(9.5).strong().color(color)).on_hover_text(tip);
                        super::presets::menu(ui, &mut project.tracks[index], device, session);
                    })
                });
                if close {
                    keep = false;
                }
                if ui.rect_contains_pointer(ui.max_rect()) && ui.input(|i| i.pointer.any_pressed()) {
                    session.editor_focus = Some(device);
                }
                ui.data_mut(|d| d.insert_temp(folded, collapsed));
                if collapsed {
                    return;
                }
                let (bars, beats_per_bar, tempo) = (project.bars(), project.beats_per_bar, project.tempo);
                let scale = project.meter_at(session.transport.playhead).scale;
                // Edge to edge, the editor's blocks sharing their lines.
                ui.spacing_mut().item_spacing = vec2(-1.0, -1.0);
                let track = &mut project.tracks[index];
                match name.as_str() {
                    "Time" => super::time_editor::body(ui, track, device, session, &bars, beats_per_bar),
                    "Kick Synth" => super::kick_editor::body(ui, track, device, session, media),
                    "Drum Synth" => super::drum_editor::body(ui, track, device, session),
                    "Acid Synth" => super::acid_editor::body(ui, track, device, session, scale),
                    "Drum Machine" => super::drum_machine_editor::body(ui, track, device, session, media, tempo),
                    "Ducker" => super::duck_editor::body(ui, track, device, session, &sources),
                    "EQ" | "Compressor" | "Multiband" | "Distortion" | "Delay" | "Reverb" => super::fx_editor::body(ui, track, device, session, &name, tempo),
                    _ => polysynth_body(ui, track, device, session, media),
                }
            });
        if !keep {
            session.synth_editors.remove(&device);
        }
    }
    pad_editors(ctx, project, session, media);
}

/// The drum machine pads whose sounds are open in their synth's own editor. Each is edited as a
/// device on a stand-in track, and what changes goes back into the pad.
fn pad_editors(ctx: &egui::Context, project: &mut Project, session: &mut Session, media: &mut MediaCache) {
    use crate::model::drum_machine::{STAND_IN, Source, source_device, stand_in_device};
    for (machine, pad) in session.pad_editors.clone() {
        let found = project.tracks.iter().enumerate().find_map(|(t, track)| {
            let d = track.devices.iter().find(|d| d.id == machine)?;
            let p = d.kit.as_ref()?.pads.get(pad)?;
            source_device(p.source)?;
            Some((t, p.clone(), d.samples.get(pad).cloned().flatten()))
        });
        let Some((t, sound, sample)) = found else {
            session.pad_editors.remove(&(machine, pad));
            continue;
        };
        let id = stand_in_device(machine, pad);
        let Some(device) = sound.as_device(id, sample.clone()) else { continue };
        let name = device.name.clone();
        let mut stand_in = crate::model::Track::new(STAND_IN, project.tracks[t].name.clone(), project.tracks[t].color);
        stand_in.devices.push(device);
        let title = format!("{} · {name} · {}", sound.name, project.tracks[t].name);
        let mut keep = true;
        egui::Window::new(&title)
            .id(egui::Id::new(("pad_editor", machine, pad)))
            .title_bar(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - vec2(400.0, 240.0))
            .frame(Frame::window(&ctx.style()).inner_margin(0))
            .show(ctx, |ui| {
                let folded = egui::Id::new(("pad_editor_folded", machine, pad));
                let mut collapsed = ui.data(|d| d.get_temp::<bool>(folded)).unwrap_or(false);
                if header(ui, |ui| super::window::header(ui, &title, Some(&mut collapsed), |ui| super::presets::menu(ui, &mut stand_in, id, session))) {
                    keep = false;
                }
                ui.data_mut(|d| d.insert_temp(folded, collapsed));
                if collapsed {
                    return;
                }
                ui.spacing_mut().item_spacing = vec2(-1.0, -1.0);
                match sound.source {
                    Source::Kick => super::kick_editor::body(ui, &mut stand_in, id, session, media),
                    _ => super::drum_editor::body(ui, &mut stand_in, id, session),
                }
            });
        if !keep {
            session.pad_editors.remove(&(machine, pad));
        }
        // What changed goes back into the pad, and a kick's click sample into the pad's sample.
        let edited = &stand_in.devices[0];
        let Some(d) = project.tracks[t].devices.iter_mut().find(|d| d.id == machine) else { continue };
        let Some(p) = d.kit.as_mut().and_then(|k| k.pads.get_mut(pad)) else { continue };
        let before = p.clone();
        p.take_from(edited);
        let changed = *p != before;
        let click = edited.samples.first().cloned().flatten();
        let sample_changed = sound.source == Source::Kick && click != sample;
        if sample_changed && let Some(slot) = d.samples.get_mut(pad) {
            *slot = click;
        }
        if (changed || sample_changed) && session.action_label.is_none() {
            session.action_label = Some("Edit Pad Sound".into());
        }
    }
}
