//! The Kick Synth's editor: the hit drawn with its amplitude envelope and pitch curve over it, their
//! handles to drag; the click and the knock beside it; then a row of cards for the pitch, the
//! envelope, what velocity moves, the effects and the rumble.

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Pos2, Sense, Shape, Stroke, Ui, pos2, vec2};

use std::path::PathBuf;

use super::synth_editor::{choice, knob, toggle, value};
use super::theme;
use super::widgets::{self, Form, block, block_in_row};
use crate::audio::kick::{amp_at, pitch_at, preview};
use crate::audio_data::AudioBuffer;
use crate::media_cache::MediaCache;
use crate::model::{MediaRef, ParamTarget, Track, Uid, kick};
use crate::session::{FileDrag, Session};

const T_MAX: f32 = 3.6;
const RATE: f32 = 48000.0;
const GRAPH_W: f32 = 640.0;
const GRAPH_H: f32 = 210.0;
/// The click and knock blocks beside the graph.
const SIDE_W: f32 = 290.0;
/// The cards under them: five across the same width.
const CARD_W: f32 = (GRAPH_W + SIDE_W - 1.0 + 4.0) / 5.0;
const SWEEP_MAX: f32 = 48.0;
const HIT: f32 = 9.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Handle {
    Attack,
    Hold,
    Decay,
    Curve,
    Sweep,
    SweepTime,
    SweepCurve,
    Bend,
    BendTime,
}

struct Envelope {
    attack: f32,
    hold: f32,
    decay: f32,
    curve: f32,
    sweep: f32,
    sweep_time: f32,
    sweep_curve: f32,
    bend: f32,
    bend_time: f32,
}

impl Envelope {
    fn pitch(&self, t: f32) -> f32 {
        pitch_at(t as f64, self.sweep as f64, self.sweep_time as f64, self.sweep_curve as f64, self.bend as f64, self.bend_time as f64) as f32
    }
}

fn read(track: &Track, device: Uid, playhead: f64) -> Envelope {
    let v = |i| value(track, device, i, playhead);
    Envelope {
        attack: v(kick::ATTACK) / 1000.0,
        hold: v(kick::HOLD) / 1000.0,
        decay: v(kick::DECAY) / 1000.0,
        curve: v(kick::CURVE) / 100.0,
        sweep: v(kick::SWEEP),
        sweep_time: v(kick::SWEEP_TIME) / 1000.0,
        sweep_curve: v(kick::SWEEP_CURVE) / 100.0,
        bend: v(kick::BEND),
        bend_time: v(kick::BEND_TIME) / 1000.0,
    }
}

fn set(track: &mut Track, device: Uid, index: usize, real: f32) {
    if let Some(p) = track.param_mut(ParamTarget::Device { device, param: index }) {
        p.value = p.normalize(real);
    }
}

fn curve_for(level: f32) -> f32 {
    let level = level.clamp(0.01, 0.99);
    ((level.ln() / 0.5f32.ln()).log2() / 3.0).clamp(-1.0, 1.0)
}

fn values(track: &Track, device: Uid) -> Vec<f32> {
    track.devices.iter().find(|d| d.id == device).map_or_else(Vec::new, |d| d.params.iter().map(|p| p.denormalize(p.value)).collect())
}

/// The kick rendered for display, kept until a parameter or the click sample changes.
fn cached_wave(ui: &Ui, key: &str, device: Uid, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], span: f32) -> Arc<AudioBuffer> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    span.to_bits().hash(&mut h);
    for v in params {
        v.to_bits().hash(&mut h);
    }
    for b in samples {
        b.as_ref().map(Arc::as_ptr).hash(&mut h);
    }
    let hash = h.finish();
    let id = egui::Id::new((key, device));
    if let Some((k, wave)) = ui.ctx().data(|d| d.get_temp::<(u64, Arc<AudioBuffer>)>(id))
        && k == hash
    {
        return wave;
    }
    let wave = preview(params, samples, span, RATE);
    let wave = Arc::new(AudioBuffer::new(RATE as u32, wave.clone(), wave));
    ui.ctx().data_mut(|d| d.insert_temp(id, (hash, wave.clone())));
    wave
}

fn graph(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, samples: &[Option<Arc<AudioBuffer>>]) {
    let playhead = session.transport.playhead;
    let (rect, response) = ui.allocate_exact_size(vec2(GRAPH_W, GRAPH_H), Sense::click_and_drag());
    let plot = rect.shrink2(vec2(10.0, 14.0));
    let s = read(track, device, playhead);
    let natural = {
        let params = values(track, device);
        let click = params.get(kick::CLICK_DECAY).copied().unwrap_or(10.0) / 1000.0 * 6.0;
        let rumble = if params.get(kick::RUMBLE_LEVEL).is_some_and(|l| *l > 0.0) { params.get(kick::RUMBLE_DECAY).copied().unwrap_or(0.0) / 1000.0 } else { 0.0 };
        let need = (s.attack + s.hold + s.decay).max(s.sweep_time).max(s.bend_time).max(click).max(rumble).max(0.05) * 1.3;
        [0.2, 0.3, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0].into_iter().find(|v| *v >= need).unwrap_or(T_MAX)
    };
    let span_key = ui.id().with(("kick_span", device));
    let span = if response.dragged() || response.drag_stopped() { ui.data(|d| d.get_temp::<f32>(span_key)).unwrap_or(natural) } else { natural };
    ui.data_mut(|d| d.insert_temp(span_key, span));
    let x = |t: f32| plot.left() + (t.max(0.0) / span).sqrt().min(1.0) * plot.width();
    let t_at = |px: f32| ((px - plot.left()) / plot.width()).clamp(0.0, 1.0).powi(2) * span;
    let amp_y = |v: f32| plot.bottom() - v * plot.height();
    // The pitch's rise over its base, bends down included: the base a third of the way up.
    let pitch_y = |semis: f32| plot.bottom() - ((semis + SWEEP_MAX * 0.5) / (SWEEP_MAX * 1.5)).clamp(0.0, 1.0) * plot.height();
    let end = s.attack + s.hold + s.decay;
    let curve_t = s.attack + s.hold + s.decay * 0.5;
    let sweep_mid = s.sweep_time * 0.5;
    let bend_mid = s.bend_time * 0.5;
    let handles = [
        (Handle::Attack, pos2(x(s.attack), amp_y(1.0))),
        (Handle::Hold, pos2(x(s.attack + s.hold), amp_y(1.0))),
        (Handle::Decay, pos2(x(end), amp_y(0.0))),
        (Handle::Curve, pos2(x(curve_t), amp_y(amp_at(curve_t as f64, s.attack as f64, s.hold as f64, s.decay as f64, s.curve as f64) as f32))),
        (Handle::Sweep, pos2(plot.left(), pitch_y(s.sweep + s.bend))),
        (Handle::SweepTime, pos2(x(s.sweep_time), pitch_y(s.pitch(s.sweep_time)) - 6.0)),
        (Handle::SweepCurve, pos2(x(sweep_mid), pitch_y(s.pitch(sweep_mid)))),
        (Handle::Bend, pos2(x(bend_mid), pitch_y(s.pitch(bend_mid)))),
        (Handle::BendTime, pos2(x(s.bend_time), pitch_y(0.0))),
    ];
    let nearest = |p: Pos2| handles.iter().filter(|(_, h)| h.distance(p) <= HIT).min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p))).map(|(k, _)| *k);
    let key = ui.id().with(("kick_handle", device));
    if response.drag_started()
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let picked = nearest(origin);
        ui.data_mut(|d| match picked {
            Some(h) => d.insert_temp(key, h),
            None => d.remove::<Handle>(key),
        });
    }
    let active = ui.data(|d| d.get_temp::<Handle>(key));
    if response.dragged()
        && let (Some(handle), Some(pos)) = (active, response.interact_pointer_pos())
    {
        let ms = |t: f32| t * 1000.0;
        let semis_at = |py: f32| (plot.bottom() - py) / plot.height() * SWEEP_MAX * 1.5 - SWEEP_MAX * 0.5;
        match handle {
            Handle::Attack => set(track, device, kick::ATTACK, ms(t_at(pos.x))),
            Handle::Hold => set(track, device, kick::HOLD, ms(t_at(pos.x) - s.attack)),
            Handle::Decay => set(track, device, kick::DECAY, ms(t_at(pos.x) - s.attack - s.hold)),
            Handle::Curve => set(track, device, kick::CURVE, curve_for((plot.bottom() - pos.y) / plot.height()) * 100.0),
            Handle::Sweep => set(track, device, kick::SWEEP, semis_at(pos.y) - s.bend),
            Handle::SweepTime => set(track, device, kick::SWEEP_TIME, ms(t_at(pos.x))),
            Handle::SweepCurve => {
                if s.sweep > 0.1 {
                    let share = (semis_at(pos.y) - s.bend * crate::audio::kick::sweep_at(sweep_mid as f64, s.bend_time as f64, 0.6) as f32) / s.sweep;
                    set(track, device, kick::SWEEP_CURVE, curve_for(share) * 100.0);
                }
            }
            Handle::Bend => {
                let bend_share = crate::audio::kick::sweep_at(bend_mid as f64, s.bend_time as f64, 0.6) as f32;
                let sweep_part = s.sweep * crate::audio::kick::sweep_at(bend_mid as f64, s.sweep_time as f64, s.sweep_curve as f64) as f32;
                set(track, device, kick::BEND, (semis_at(pos.y) - sweep_part) / bend_share.max(0.05));
            }
            Handle::BendTime => set(track, device, kick::BEND_TIME, ms(t_at(pos.x))),
        }
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
    if response.drag_stopped() {
        ui.data_mut(|d| d.remove::<Handle>(key));
    }
    let hovered = response.hover_pos().and_then(nearest);
    if hovered.is_some() && active.is_none() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::bg());
    for ms in [5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2000.0, 3000.0].into_iter().filter(|ms| *ms / 1000.0 < span * 0.98) {
        let gx = x(ms / 1000.0);
        painter.line_segment([pos2(gx, plot.top()), pos2(gx, plot.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
        let label = if ms >= 1000.0 { format!("{}s", ms / 1000.0) } else { format!("{ms}ms") };
        painter.text(pos2(gx + 3.0, rect.bottom() - 7.0), Align2::LEFT_CENTER, label, FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
    }
    // The base pitch's line, which the sweep rises over and a bend down goes under.
    painter.line_segment([pos2(plot.left(), pitch_y(0.0)), pos2(plot.right(), pitch_y(0.0))], Stroke::new(1.0_f32, theme::clip_loop().gamma_multiply(0.3)));
    painter.line_segment([pos2(plot.left(), plot.bottom()), pos2(plot.right(), plot.bottom())], Stroke::new(1.0_f32, theme::grid_beat()));

    let wave = cached_wave(ui, "kick_wave", device, &values(track, device), samples, span);
    super::preview::paint_samples(&painter, plot, &wave, &|px| (t_at(px) * RATE) as f64, track.color.gamma_multiply(0.55));

    let steps = 220;
    let amp: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let px = plot.left() + i as f32 / steps as f32 * plot.width();
            let t = t_at(px);
            pos2(px, amp_y(amp_at(t as f64, s.attack as f64, s.hold as f64, s.decay as f64, s.curve as f64) as f32))
        })
        .collect();
    for pair in amp.windows(2) {
        painter.add(Shape::convex_polygon(vec![pair[0], pair[1], pos2(pair[1].x, plot.bottom()), pos2(pair[0].x, plot.bottom())], theme::accent().gamma_multiply(0.12), Stroke::NONE));
    }
    painter.add(Shape::line(amp, Stroke::new(2.0_f32, theme::accent())));
    let pitch: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let px = plot.left() + i as f32 / steps as f32 * plot.width();
            pos2(px, pitch_y(s.pitch(t_at(px))))
        })
        .collect();
    painter.add(Shape::dashed_line(&pitch, Stroke::new(1.6_f32, theme::clip_loop()), 6.0, 4.0));

    for (handle, at) in handles {
        let color = match handle {
            Handle::Sweep | Handle::SweepTime | Handle::SweepCurve => theme::clip_loop(),
            Handle::Bend | Handle::BendTime => theme::violet(),
            _ => theme::accent(),
        };
        let lit = active == Some(handle) || hovered == Some(handle);
        let radius = if lit { 6.0 } else { 4.5 };
        if matches!(handle, Handle::Curve | Handle::SweepCurve | Handle::Bend) {
            painter.circle_stroke(at, radius, Stroke::new(2.0_f32, color));
        } else {
            painter.circle_filled(at, radius, color);
        }
        if lit {
            painter.circle_stroke(at, radius + 3.0, Stroke::new(1.0_f32, color.gamma_multiply(0.5)));
        }
    }
    let mut right = rect.right_top() + vec2(-10.0, 8.0);
    for (label, color) in [("BEND", theme::violet()), ("PITCH", theme::clip_loop()), ("AMP", theme::accent())] {
        let w = painter.text(right, Align2::RIGHT_TOP, label, FontId::proportional(10.0), color).width();
        right.x -= w + 8.0;
    }
    let tip = match hovered.or(active) {
        Some(Handle::Attack) => "Attack",
        Some(Handle::Hold) => "Hold",
        Some(Handle::Decay) => "Decay length",
        Some(Handle::Curve) => "Decay curve",
        Some(Handle::Sweep) => "Pitch sweep depth",
        Some(Handle::SweepTime) => "Pitch sweep time",
        Some(Handle::SweepCurve) => "Pitch sweep curve",
        Some(Handle::Bend) => "Bend depth, the second stage",
        Some(Handle::BendTime) => "Bend time",
        None => "Drag the handles to shape the hit",
    };
    painter.text(rect.right_top() + vec2(-10.0, 24.0), Align2::RIGHT_TOP, tip, FontId::proportional(10.0), theme::text_dim());
}

fn click_preview(ui: &mut Ui, track: &Track, device: Uid, samples: &[Option<Arc<AudioBuffer>>]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::bg());
    let mut params = values(track, device);
    if params.len() > kick::WIDTH {
        params[kick::SUB_LEVEL] = 0.0;
        params[kick::CLICK_LEVEL] = 100.0;
        params[kick::DRIVE] = 0.0;
        params[kick::KNOCK_LEVEL] = 0.0;
        params[kick::RUMBLE_LEVEL] = 0.0;
        params[kick::PUNCH] = 0.0;
    }
    let span = if params.get(kick::CLICK_TYPE).is_some_and(|v| v.round() as usize == kick::SAMPLE_CLICK) { 0.25 } else { 0.05 };
    let wave = cached_wave(ui, "kick_click", device, &params, samples, span);
    let peak = (0..wave.len()).fold(1e-6f32, |m, i| m.max(wave.sample(i).abs()));
    let normalized: Vec<f32> = (0..wave.len()).map(|i| wave.sample(i) / peak).collect();
    let wave = AudioBuffer::new(wave.rate, normalized.clone(), normalized);
    let plot = rect.shrink2(vec2(4.0, 2.0));
    let per_px = wave.len() as f64 / plot.width() as f64;
    super::preview::paint_samples(&painter, plot, &wave, &|x| (x - plot.left()) as f64 * per_px, theme::arm());
}

/// The click types as buttons. Sample plays the loaded sample, asking for one if none is loaded yet.
fn click_choice(ui: &mut Ui, track: &mut Track, device: Uid, loaded: bool, session: &mut Session) {
    let current = value(track, device, kick::CLICK_TYPE, session.transport.playhead).round() as usize;
    let mut pick = None;
    super::widgets::segments(ui, |ui| {
        for (i, &label) in kick::CLICKS.iter().enumerate() {
            let on = i == current;
            if super::widgets::segment_in(ui, on, label, theme::arm()).clicked() && !on {
                pick = Some(i);
            }
        }
    });
    match pick {
        Some(kick::SAMPLE_CLICK) if !loaded => {
            if let Some(path) = pick_sample() {
                load_click(track, device, path);
                session.action_label = Some("Load Click Sample".into());
            }
        }
        Some(i) => set(track, device, kick::CLICK_TYPE, i as f32),
        None => {}
    }
}

fn pick_sample() -> Option<PathBuf> {
    rfd::FileDialog::new().add_filter("Audio", &["wav", "flac", "mp3", "ogg", "aif", "aiff", "m4a"]).set_title("Load click sample").pick_file()
}

/// Puts a sample in the kick's click slot and switches the click to it.
pub fn load_click(track: &mut Track, device: Uid, path: PathBuf) {
    let Some(d) = track.devices.iter_mut().find(|d| d.id == device) else { return };
    if d.samples.is_empty() {
        d.samples.push(None);
    }
    let mut media = MediaRef::default();
    media.set_path(path);
    d.samples[0] = Some(media);
    set(track, device, kick::CLICK_TYPE, kick::SAMPLE_CLICK as f32);
}

fn knobs(form: &mut Form<'_>, track: &mut Track, device: Uid, session: &mut Session, list: &[(usize, &str, Color32)]) {
    form.grid(list.len(), |ui, k| knob(ui, track, device, list[k].0, list[k].1, list[k].2, session));
}

fn note(form: &mut Form<'_>, text: &str) {
    form.note(text);
}

pub fn body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, media: &mut MediaCache) {
    let click = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.first().cloned().flatten());
    let samples = vec![click.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| media.audio(p))];
    let playhead = session.transport.playhead;
    let (amp, pitch, bend, knock, fx, rumble, play) = (theme::accent(), theme::clip_loop(), theme::violet(), theme::solo(), theme::violet(), theme::clip_loop(), theme::text_dim());
    ui.horizontal_top(|ui| {
        block(ui, GRAPH_W, |form| {
            form.heading_with("Hit", |ui| {
                widgets::caption(ui, "the sub's envelope, its pitch and the bend under it");
            });
            form.area(|ui| graph(ui, track, device, session, &samples));
            knobs(form, track, device, session, &[(kick::SUB_LEVEL, "Level", amp), (kick::PITCH, "Pitch", amp), (kick::SHAPE, "Shape", amp), (kick::ATTACK, "Attack", amp), (kick::HOLD, "Hold", amp), (kick::DECAY, "Decay", amp), (kick::CURVE, "Curve", amp)]);
        });
        ui.vertical(|ui| {
            let response = block(ui, SIDE_W, |form| {
                form.heading("Click");
                form.line(|ui| click_choice(ui, track, device, click.is_some(), session));
                form.area(|ui| click_preview(ui, track, device, &samples));
                if value(track, device, kick::CLICK_TYPE, playhead).round() as usize == kick::SAMPLE_CLICK {
                    form.line(|ui| {
                        if widgets::segment(ui, false, "Load…").clicked()
                            && let Some(path) = pick_sample()
                        {
                            load_click(track, device, path);
                            session.action_label = Some("Load Click Sample".into());
                        }
                        let name = click.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| p.file_name()).map_or("Drop a sample here".to_string(), |n| n.to_string_lossy().into_owned());
                        ui.add_space(8.0);
                        widgets::caption(ui, name);
                    });
                }
                knobs(form, track, device, session, &[(kick::CLICK_LEVEL, "Level", theme::arm()), (kick::CLICK_DECAY, "Decay", theme::arm()), (kick::CLICK_TONE, "Tone", theme::arm())]);
            });
            if response.dnd_hover_payload::<FileDrag>().is_some() {
                ui.painter().rect_stroke(response.rect, 0.0, Stroke::new(2.0_f32, theme::arm()), egui::StrokeKind::Inside);
            }
            if let Some(file) = response.dnd_release_payload::<FileDrag>() {
                load_click(track, device, file.0.clone());
                session.action_label = Some("Load Click Sample".into());
            }
            block(ui, SIDE_W, |form| {
                form.heading("Knock");
                knobs(form, track, device, session, &[(kick::KNOCK_LEVEL, "Level", knock), (kick::KNOCK_RATIO, "Ratio", knock), (kick::KNOCK_DECAY, "Decay", knock), (kick::KNOCK_FM, "FM", knock)]);
                note(form, "The beater's own tone: a second wave at a ratio of the body, dying sooner; FM lets it bend the body's wave");
            });
        });
    });
    let row = egui::Id::new(("kick_row", device));
    ui.horizontal_top(|ui| {
        block_in_row(ui, CARD_W, row, |form| {
            form.heading("Pitch");
            knobs(form, track, device, session, &[(kick::SWEEP, "Sweep", pitch), (kick::SWEEP_TIME, "Time", pitch), (kick::SWEEP_CURVE, "Curve", pitch), (kick::BEND, "Bend", bend), (kick::BEND_TIME, "Bend Time", bend), (kick::GLIDE, "Glide", play)]);
            form.row("Key track", |ui| {
                toggle(ui, track, device, kick::KEY_TRACK, "K", amp);
                widgets::caption(ui, "from C1");
            });
            note(form, "The sweep is the knock's fall, the bend a slower one under it, up or down. Key-tracked, a note played over one still held slides into it over the Glide");
        });
        block_in_row(ui, CARD_W, row, |form| {
            form.heading_with("Gate", |ui| {
                choice(ui, track, device, kick::GATE, &["Off", "On"], amp);
            });
            knobs(form, track, device, session, &[(kick::RELEASE, "Release", amp), (kick::VELOCITY, "Velocity", play), (kick::VARIATION, "Variation", play)]);
            note(form, "Gated, a hit ends Release after its note, so a note's length cuts a long kick. Velocity is how much a soft hit loses in level; Variation wanders every hit in pitch, level and click");
        });
        block_in_row(ui, CARD_W, row, |form| {
            form.heading("Velocity to");
            knobs(form, track, device, session, &[(kick::VEL_SWEEP, "Sweep", pitch), (kick::VEL_CLICK, "Click", theme::arm()), (kick::VEL_DRIVE, "Drive", fx), (kick::VEL_DECAY, "Decay", amp)]);
            note(form, "What a soft hit loses besides its level: its pitch sweep, its click, its drive and its length");
        });
        block_in_row(ui, CARD_W, row, |form| {
            form.heading_with("Drive", |ui| {
                choice(ui, track, device, kick::DRIVE_MODE, &kick::DRIVES, fx);
            });
            knobs(form, track, device, session, &[(kick::PUNCH, "Punch", fx), (kick::DRIVE, "Drive", fx), (kick::CRUSH, "Crush", fx), (kick::TONE, "Tone", fx), (kick::LOW_CUT, "Low Cut", fx)]);
            note(form, "Punch is a short push of the first moments into the drive; Low Cut takes out what the system can't play");
        });
        block_in_row(ui, CARD_W, row, |form| {
            form.heading("Rumble");
            knobs(form, track, device, session, &[(kick::RUMBLE_LEVEL, "Level", rumble), (kick::RUMBLE_DECAY, "Decay", rumble), (kick::RUMBLE_TONE, "Tone", rumble), (kick::WIDTH, "Width", play), (kick::OUTPUT, "Output", play)]);
            note(form, "A dark tail under the hit, fed back and rounded off. Width spreads the noise click and the rumble; the sub stays in the middle");
        });
    });
}
