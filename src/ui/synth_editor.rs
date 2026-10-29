use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::devices::param_knob_labeled;
use super::theme;
use super::widgets::{self, Form, block_in_row};
use crate::media_cache::MediaCache;
use crate::model::{ModSource, Modulator, ParamTarget, Project, Track, Uid, poly};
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

/// An oscillator's cycle as its warp makes it; Sync's spans its source's cycle, which it says.
fn wave_preview(painter: &egui::Painter, rect: Rect, picture: &crate::audio::synth::Picture, osc: usize, position: f32, color: Color32) {
    painter.line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0_f32, theme::grid_beat()));
    line(painter, rect.shrink2(vec2(10.0, 6.0)), &picture.cycle(osc, position as f64, 400), Stroke::new(1.8_f32, color));
    if let Some(source) = picture.synced_to(osc) {
        painter.text(rect.right_top() + vec2(-4.0, 2.0), Align2::RIGHT_TOP, format!("a cycle of Osc {}", source + 1), FontId::proportional(9.5), theme::text_dim());
    }
}

/// A sample's waveform across `rect`, a pixel column at a time; or, without one, how to give it one.
fn waveform(painter: &egui::Painter, rect: Rect, buffer: Option<&crate::audio_data::AudioBuffer>, color: Color32) -> bool {
    let Some(b) = buffer else {
        painter.text(rect.center(), Align2::CENTER_CENTER, "Drop a sample here or load one", FontId::proportional(11.0), theme::text_dim());
        return false;
    };
    let len = b.len() as f64;
    let mid = rect.center().y;
    for x in 0..rect.width() as usize {
        let a = x as f64 / rect.width() as f64 * len;
        let e = (x + 1) as f64 / rect.width() as f64 * len;
        if let Some([lo, hi]) = b.range(a, e) {
            let px = rect.left() + x as f32 + 0.5;
            painter.line_segment([pos2(px, mid - hi * rect.height() * 0.45), pos2(px, mid - lo * rect.height() * 0.45)], Stroke::new(1.0_f32, color));
        }
    }
    true
}

fn sample_preview(painter: &egui::Painter, rect: Rect, buffer: Option<&crate::audio_data::AudioBuffer>, start: f32, color: Color32) {
    if !waveform(painter, rect, buffer, color.gamma_multiply(0.8)) {
        return;
    }
    let x = rect.left() + start * rect.width();
    painter.rect_filled(Rect::from_min_max(rect.min, pos2(x, rect.bottom())), 0.0, Color32::from_black_alpha(120));
    painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.5_f32, theme::select()));
}

/// What a Granular oscillator does, over its sample: where its grains are taken from (Spray either
/// side of the Position, or of where Scan has moved it to while it plays, wrapping round), and, while
/// it plays, each grain sounding as the stretch it reads, shaped by its window and as bright as its
/// window is loud, with where it has got to. Silent, one grain's length shows at the Position, and
/// how many overlap.
#[allow(clippy::too_many_arguments)]
fn granular_preview(painter: &egui::Painter, rect: Rect, buffer: Option<&crate::audio_data::AudioBuffer>, position: f32, spray: f32, size_ms: f32, density: f32, view: Option<&crate::audio::synth::GrainView>, color: Color32) {
    if !waveform(painter, rect, buffer, color.gamma_multiply(if view.is_some() { 0.35 } else { 0.6 })) {
        return;
    }
    let x = |f: f32| rect.left() + f * rect.width();
    // Where grains come from: Spray either side of the Position, or of where the scan has got to.
    let centre = view.map_or(position, |v| v.scan);
    let (from, to) = (centre - spray, centre + spray);
    let band = |a: f32, b: f32| painter.rect_filled(Rect::from_min_max(pos2(x(a.max(0.0)), rect.top()), pos2(x(b.min(1.0)), rect.bottom())), 0.0, color.gamma_multiply(0.12));
    band(from, to);
    if from < 0.0 {
        band(from + 1.0, 1.0);
    }
    if to > 1.0 {
        band(0.0, to - 1.0);
    }
    painter.line_segment([pos2(x(position), rect.top()), pos2(x(position), rect.bottom())], Stroke::new(1.5_f32, theme::select()));
    // A grain: its window over the stretch it reads, standing on the bottom.
    let hump = |a: f32, b: f32, height: f32, fill: Color32, stroke: Stroke| {
        let points: Vec<_> = (0..=24)
            .map(|k| {
                let t = k as f32 / 24.0;
                let w = 0.5 - 0.5 * (std::f32::consts::TAU * t).cos();
                pos2(x(a + (b - a) * t).clamp(rect.left(), rect.right()), rect.bottom() - w * height)
            })
            .collect();
        painter.add(Shape::convex_polygon(points.clone(), fill, Stroke::NONE));
        painter.add(Shape::line(points, stroke));
    };
    let tall = rect.height() * 0.8;
    match view {
        Some(view) => {
            for g in &view.grains[..view.count] {
                hump(g.from, g.to, tall * (0.35 + 0.65 * g.level), color.gamma_multiply(0.05 + 0.25 * g.level), Stroke::new(1.0_f32, color.gamma_multiply(0.3 + 0.7 * g.level)));
                let head = x(g.at);
                if (rect.left()..=rect.right()).contains(&head) {
                    painter.line_segment([pos2(head, rect.bottom()), pos2(head, rect.bottom() - tall * g.level)], Stroke::new(1.5_f32, color));
                }
            }
            let scan = x(view.scan);
            painter.line_segment([pos2(scan, rect.top()), pos2(scan, rect.bottom())], Stroke::new(1.0_f32, color.gamma_multiply(0.8)));
            painter.text(rect.left_top() + vec2(4.0, 3.0), Align2::LEFT_TOP, format!("{} sounding", view.count), FontId::proportional(10.0), theme::text_dim());
        }
        None => {
            // One grain's length at the sample's own pitch, and how many sound at once.
            if let Some(b) = buffer {
                let length = size_ms / 1000.0 * b.rate as f32 / b.len().max(1) as f32;
                hump(position, position + length, tall * 0.6, color.gamma_multiply(0.15), Stroke::new(1.0_f32, color.gamma_multiply(0.7)));
            }
            let overlap = (density * size_ms / 1000.0).max(1.0);
            painter.text(rect.left_top() + vec2(4.0, 3.0), Align2::LEFT_TOP, format!("{overlap:.0} at once"), FontId::proportional(10.0), theme::text_dim());
        }
    }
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
        // Every oscillator as the picture reads it, since a warp draws another's wave into this one.
        let count = track.devices.iter().find(|d| d.id == device).map_or(0, |d| d.params.len());
        let params: Vec<f32> = (0..count).map(|i| value(track, device, i, playhead)).collect();
        let sampled: Vec<Option<Arc<crate::audio::synth::Table>>> = (0..poly::OSC_COUNT)
            .map(|o| {
                let field = |f: usize| params.get(poly::osc(o, f)).map_or(0, |v| v.round() as usize);
                if field(poly::MODE) != 1 || field(poly::TABLE) != poly::SAMPLE_TABLE {
                    return None;
                }
                let media_file = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.get(o).cloned().flatten());
                media_file.and_then(|m| m.path.as_deref().and_then(|p| media.audio(p))).map(|b| crate::audio::synth::ensure_sample_table(&b))
            })
            .collect();
        let picture = crate::audio::synth::Picture::new(&params, std::array::from_fn(|o| sampled[o].as_deref()));
        form.area(|ui| {
            let height = if mode == 1 { TABLE_H } else { PREVIEW_H };
            let (rect, area) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            if mode == poly::GRANULAR {
                area.on_hover_text("Grains are taken from the shaded stretch: Spray either side of the Position (the bright line), moving with Scan while it plays. Each grain sounding is drawn over the stretch of the sample it reads, as bright as it is loud, with a line where it has got to.");
            }
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme::bg());
            let shade = if on { color } else { color.gamma_multiply(0.35) };
            match mode {
                poly::SAMPLE => sample_preview(&painter, rect.shrink(4.0), buffer.as_deref(), v(track, poly::POSITION) / 100.0, shade),
                poly::GRANULAR => {
                    let view = session.grains.get(&(device, osc)).filter(|(_, when)| when.elapsed().as_secs_f32() < 0.25).map(|(view, _)| view);
                    granular_preview(&painter, rect.shrink(4.0), buffer.as_deref(), v(track, poly::POSITION) / 100.0, v(track, poly::GRAIN_SPRAY) / 100.0, v(track, poly::GRAIN_SIZE), v(track, poly::GRAIN_DENSITY), view, shade);
                }
                1 => {
                    let frames = match (&sampled[osc], from_sample) {
                        (Some(t), _) => picture.frames(osc, t.frames(), 128),
                        (None, true) => Vec::new(),
                        (None, false) => picture.frames(osc, 16, 128),
                    };
                    if frames.is_empty() {
                        painter.text(rect.center(), Align2::CENTER_CENTER, "Drop a sample here or load one to build a wavetable", FontId::proportional(11.0), theme::text_dim());
                    } else {
                        super::wavetable::paint(&painter, rect.shrink(2.0), frames, v(track, poly::POSITION) / 100.0, shade);
                    }
                }
                _ => wave_preview(&painter, rect, &picture, osc, v(track, poly::POSITION) / 100.0, shade),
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

/// What each note's pressure, timbre (CC 74) and pitch bend move, from an MPE controller or the
/// curves drawn over the notes in the note editor: a modulator of each, mapped as any, its button
/// starting it mapping (adding it the first time).
pub(super) fn mpe(form: &mut Form<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    form.heading("MPE");
    form.line(|ui| {
        widgets::segments(ui, |ui| {
            for source in [ModSource::Pressure, ModSource::Timbre, ModSource::Pitch] {
                let Some(d) = track.devices.iter().position(|d| d.id == device) else { return };
                let found = track.devices[d].modulators.iter().position(|m| m.source == source);
                let m = found.unwrap_or(track.devices[d].modulators.len());
                let mapping = session.mapping == Some((device, m));
                let count = found.map_or(0, |m| track.devices[d].modulators[m].targets.len());
                let label = if count > 0 { format!("{} · {count}", source.label()) } else { source.label().to_string() };
                let hover = format!("Map what each note's {} moves: click knobs to map or unmap them, Alt-drag one to set how far", source.label().to_lowercase());
                if widgets::segment_in(ui, mapping, RichText::new(label).size(10.5), super::modulators::color(m)).on_hover_text(hover).clicked() {
                    if found.is_none() {
                        track.devices[d].modulators.push(Modulator::expression(source, Vec::new()));
                        session.action_label = Some("Add Modulator".into());
                    }
                    session.mapping = if mapping { None } else { Some((device, m)) };
                    session.modulator = Some((device, m));
                }
            }
        });
    });
    form.paragraph(RichText::new("Each moves what it maps for its own note alone; they show among the modulators").size(10.5).color(theme::text_dim()));
}

pub fn has_editor(device: &crate::model::Device) -> bool {
    device.plugin.is_none() && (matches!(device.name.as_str(), "Polysynth" | "Kick Synth" | "Drum Synth" | "String Synth" | "Wind Synth" | "Drum Machine" | "Acid Synth" | "Ducker" | "Time") || super::fx_editor::EFFECTS.contains(&device.name.as_str()))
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
            let knobs = [(poly::CUTOFF, "Cutoff"), (poly::RESONANCE, "Reso"), (poly::DRIVE, "Drive"), (poly::KEY_TRACK, "Key Track"), (poly::FILTER_ENV, "Env Amt")];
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
            mpe(form, track, device, session);
            form.paragraph(RichText::new("Right-click a knob to automate it. Drop audio files from the browser onto an oscillator to sample them.").size(10.5).color(theme::text_dim()));
        });
    });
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
        let keys = super::devices::key_sources(project, project.tracks[index].id);
        let midi = session.midi_device == Some(device);
        egui::Window::new(&title)
            .id(egui::Id::new(("synth_editor", device)))
            .title_bar(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - vec2(470.0, 260.0))
            .frame(super::window::frame(ctx))
            .show(ctx, |ui| {
                let folded = egui::Id::new(("synth_editor_folded", device));
                let mut collapsed = ui.data(|d| d.get_temp::<bool>(folded)).unwrap_or(false);
                let close = super::window::header(ui, &title, Some(&mut collapsed), |ui| {
                    let tip = if midi { "Live MIDI plays this device" } else { "Click to play this device from MIDI, as clicking the window does" };
                    if super::widgets::segment_in(ui, midi, RichText::new("MIDI").size(9.5).strong(), theme::accent()).on_hover_text(tip).clicked() {
                        session.editor_focus = Some(device);
                    }
                    super::presets::menu(ui, &mut project.tracks[index], device, session);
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
                    "String Synth" => super::string_editor::body(ui, track, device, session),
                    "Wind Synth" => super::wind_editor::body(ui, track, device, session),
                    "Acid Synth" => super::acid_editor::body(ui, track, device, session, scale),
                    "Drum Machine" => super::drum_machine_editor::body(ui, track, device, session, media, tempo),
                    "Ducker" => super::duck_editor::body(ui, track, device, session, &keys),
                    "Polysynth" => polysynth_body(ui, track, device, session, media),
                    name if super::fx_editor::EFFECTS.contains(&name) => super::fx_editor::body(ui, track, device, session, name, tempo),
                    _ => {}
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
            .frame(super::window::frame(ctx))
            .show(ctx, |ui| {
                let folded = egui::Id::new(("pad_editor_folded", machine, pad));
                let mut collapsed = ui.data(|d| d.get_temp::<bool>(folded)).unwrap_or(false);
                if super::window::header(ui, &title, Some(&mut collapsed), |ui| super::presets::menu(ui, &mut stand_in, id, session)) {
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
