use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Pos2, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::synth_editor::{choice, knob, panel, toggle, value};
use super::theme;
use crate::audio::kick::{amp_at, preview, sweep_at};
use crate::model::{ParamTarget, Track, Uid, kick};
use crate::session::Session;

const T_MAX: f32 = 3.6;
const RATE: f32 = 48000.0;
const GRAPH_W: f32 = 640.0;
const GRAPH_H: f32 = 210.0;
const SWEEP_MAX: f32 = 48.0;
const HIT: f32 = 9.0;
const AMP: Color32 = Color32::from_rgb(88, 196, 173);
const PITCH: Color32 = Color32::from_rgb(240, 198, 116);
const CLICK: Color32 = Color32::from_rgb(204, 102, 102);
const FX: Color32 = Color32::from_rgb(195, 151, 216);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Handle {
    Attack,
    Hold,
    Decay,
    Curve,
    Sweep,
    SweepTime,
    SweepCurve,
}

struct Envelope {
    attack: f32,
    hold: f32,
    decay: f32,
    curve: f32,
    sweep: f32,
    sweep_time: f32,
    sweep_curve: f32,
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

fn cached_wave(ui: &Ui, device: Uid, params: &[f32], span: f32) -> Arc<Vec<f32>> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    span.to_bits().hash(&mut h);
    for v in params {
        v.to_bits().hash(&mut h);
    }
    let key = h.finish();
    let id = egui::Id::new(("kick_wave", device));
    if let Some((k, wave)) = ui.ctx().data(|d| d.get_temp::<(u64, Arc<Vec<f32>>)>(id))
        && k == key
    {
        return wave;
    }
    let wave = Arc::new(preview(params, span, RATE));
    ui.ctx().data_mut(|d| d.insert_temp(id, (key, wave.clone())));
    wave
}

fn graph(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let (rect, response) = ui.allocate_exact_size(vec2(GRAPH_W, GRAPH_H), Sense::click_and_drag());
    let plot = rect.shrink2(vec2(10.0, 14.0));
    let s = read(track, device, playhead);
    let natural = {
        let click = values(track, device).get(kick::CLICK_DECAY).copied().unwrap_or(10.0) / 1000.0 * 6.0;
        let need = (s.attack + s.hold + s.decay).max(s.sweep_time).max(click).max(0.05) * 1.3;
        [0.2, 0.3, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0].into_iter().find(|v| *v >= need).unwrap_or(T_MAX)
    };
    let span_key = ui.id().with(("kick_span", device));
    let span = if response.dragged() || response.drag_stopped() { ui.data(|d| d.get_temp::<f32>(span_key)).unwrap_or(natural) } else { natural };
    ui.data_mut(|d| d.insert_temp(span_key, span));
    let x = |t: f32| plot.left() + (t.max(0.0) / span).sqrt().min(1.0) * plot.width();
    let t_at = |px: f32| ((px - plot.left()) / plot.width()).clamp(0.0, 1.0).powi(2) * span;
    let amp_y = |v: f32| plot.bottom() - v * plot.height();
    let pitch_y = |semis: f32| plot.bottom() - (semis / SWEEP_MAX).clamp(0.0, 1.0) * plot.height();
    let end = s.attack + s.hold + s.decay;
    let curve_t = s.attack + s.hold + s.decay * 0.5;
    let sweep_mid = s.sweep_time * 0.5;
    let handles = [
        (Handle::Attack, pos2(x(s.attack), amp_y(1.0))),
        (Handle::Hold, pos2(x(s.attack + s.hold), amp_y(1.0))),
        (Handle::Decay, pos2(x(end), amp_y(0.0))),
        (Handle::Curve, pos2(x(curve_t), amp_y(amp_at(curve_t, s.attack, s.hold, s.decay, s.curve)))),
        (Handle::Sweep, pos2(plot.left(), pitch_y(s.sweep))),
        (Handle::SweepTime, pos2(x(s.sweep_time), pitch_y(0.0) - 6.0)),
        (Handle::SweepCurve, pos2(x(sweep_mid), pitch_y(s.sweep * sweep_at(sweep_mid, s.sweep_time, s.sweep_curve)))),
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
        match handle {
            Handle::Attack => set(track, device, kick::ATTACK, ms(t_at(pos.x))),
            Handle::Hold => set(track, device, kick::HOLD, ms(t_at(pos.x) - s.attack)),
            Handle::Decay => set(track, device, kick::DECAY, ms(t_at(pos.x) - s.attack - s.hold)),
            Handle::Curve => set(track, device, kick::CURVE, curve_for((plot.bottom() - pos.y) / plot.height()) * 100.0),
            Handle::Sweep => set(track, device, kick::SWEEP, (plot.bottom() - pos.y) / plot.height() * SWEEP_MAX),
            Handle::SweepTime => set(track, device, kick::SWEEP_TIME, ms(t_at(pos.x))),
            Handle::SweepCurve => {
                if s.sweep > 0.1 {
                    set(track, device, kick::SWEEP_CURVE, curve_for((plot.bottom() - pos.y) / plot.height() * SWEEP_MAX / s.sweep) * 100.0);
                }
            }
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
    painter.rect_filled(rect, 4.0, theme::BG);
    for ms in [5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2000.0, 3000.0].into_iter().filter(|ms| *ms / 1000.0 < span * 0.98) {
        let gx = x(ms / 1000.0);
        painter.line_segment([pos2(gx, plot.top()), pos2(gx, plot.bottom())], Stroke::new(1.0_f32, theme::GRID_SUB));
        let label = if ms >= 1000.0 { format!("{}s", ms / 1000.0) } else { format!("{ms}ms") };
        painter.text(pos2(gx + 3.0, rect.bottom() - 7.0), Align2::LEFT_CENTER, label, FontId::proportional(9.0), theme::TEXT_DIM.gamma_multiply(0.7));
    }
    painter.line_segment([pos2(plot.left(), plot.bottom()), pos2(plot.right(), plot.bottom())], Stroke::new(1.0_f32, theme::GRID_BEAT));

    let wave = cached_wave(ui, device, &values(track, device), span);
    let mid = plot.center().y;
    let half = plot.height() * 0.48;
    let ink = Color32::from_gray(95);
    let mut trace: Vec<Pos2> = Vec::new();
    for px in 0..(plot.width() * 2.0) as usize {
        let left = plot.left() + px as f32 * 0.5;
        let (t0, t1) = (t_at(left), t_at(left + 0.5));
        let (a, b) = ((t0 * RATE) as usize, ((t1 * RATE).ceil() as usize).min(wave.len()));
        if a >= wave.len() {
            break;
        }
        if b <= a + 3 {
            let pos = t0 * RATE;
            let i = (pos as usize).min(wave.len() - 2);
            let v = wave[i] + (wave[i + 1] - wave[i]) * (pos - i as f32);
            trace.push(pos2(left, mid - v * half));
            continue;
        }
        if trace.len() > 1 {
            painter.add(Shape::line(std::mem::take(&mut trace), Stroke::new(1.2_f32, ink)));
        }
        trace.clear();
        let (lo, hi) = wave[a..b].iter().fold((0f32, 0f32), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        painter.line_segment([pos2(left, mid - hi * half), pos2(left, mid - lo * half)], Stroke::new(0.6_f32, ink));
    }
    if trace.len() > 1 {
        painter.add(Shape::line(trace, Stroke::new(1.2_f32, ink)));
    }

    let steps = 220;
    let amp: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let px = plot.left() + i as f32 / steps as f32 * plot.width();
            let t = t_at(px);
            pos2(px, amp_y(amp_at(t, s.attack, s.hold, s.decay, s.curve)))
        })
        .collect();
    for pair in amp.windows(2) {
        painter.add(Shape::convex_polygon(vec![pair[0], pair[1], pos2(pair[1].x, plot.bottom()), pos2(pair[0].x, plot.bottom())], AMP.gamma_multiply(0.12), Stroke::NONE));
    }
    painter.add(Shape::line(amp, Stroke::new(2.0_f32, AMP)));
    let pitch: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let px = plot.left() + i as f32 / steps as f32 * plot.width();
            pos2(px, pitch_y(s.sweep * sweep_at(t_at(px), s.sweep_time, s.sweep_curve)))
        })
        .collect();
    painter.add(Shape::dashed_line(&pitch, Stroke::new(1.6_f32, PITCH), 6.0, 4.0));

    for (handle, at) in handles {
        let color = match handle {
            Handle::Sweep | Handle::SweepTime | Handle::SweepCurve => PITCH,
            _ => AMP,
        };
        let lit = active == Some(handle) || hovered == Some(handle);
        let radius = if lit { 6.0 } else { 4.5 };
        if matches!(handle, Handle::Curve | Handle::SweepCurve) {
            painter.circle_stroke(at, radius, Stroke::new(2.0_f32, color));
        } else {
            painter.circle_filled(at, radius, color);
        }
        if lit {
            painter.circle_stroke(at, radius + 3.0, Stroke::new(1.0_f32, color.gamma_multiply(0.5)));
        }
    }
    let pitch_w = painter.text(rect.right_top() + vec2(-10.0, 8.0), Align2::RIGHT_TOP, "PITCH", FontId::proportional(10.0), PITCH).width();
    painter.text(rect.right_top() + vec2(-18.0 - pitch_w, 8.0), Align2::RIGHT_TOP, "AMP", FontId::proportional(10.0), AMP);
    let tip = match hovered.or(active) {
        Some(Handle::Attack) => "Attack",
        Some(Handle::Hold) => "Hold",
        Some(Handle::Decay) => "Decay length",
        Some(Handle::Curve) => "Decay curve",
        Some(Handle::Sweep) => "Pitch sweep depth",
        Some(Handle::SweepTime) => "Pitch sweep time",
        Some(Handle::SweepCurve) => "Pitch sweep curve",
        None => "Drag the handles to shape the sub",
    };
    painter.text(rect.right_top() + vec2(-10.0, 24.0), Align2::RIGHT_TOP, tip, FontId::proportional(10.0), theme::TEXT_DIM);
}

fn click_preview(ui: &mut Ui, track: &Track, device: Uid) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, theme::BG);
    let mut params = values(track, device);
    if params.len() > kick::SUB_LEVEL {
        params[kick::SUB_LEVEL] = 0.0;
        params[kick::CLICK_LEVEL] = 100.0;
        params[kick::DRIVE] = 0.0;
    }
    let wave = preview(&params, 0.05, 48000.0);
    let peak = wave.iter().fold(1e-6f32, |m, v| m.max(v.abs()));
    let points: Vec<Pos2> = wave
        .iter()
        .enumerate()
        .map(|(i, v)| pos2(rect.left() + 4.0 + i as f32 / wave.len() as f32 * (rect.width() - 8.0), rect.center().y - v / peak * rect.height() * 0.42))
        .collect();
    painter.add(Shape::line(points, Stroke::new(1.2_f32, CLICK)));
}

pub fn body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    ui.horizontal_top(|ui| {
        panel(ui, GRAPH_W, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("SUB").strong().size(12.0).color(theme::TEXT));
                ui.label(RichText::new("amp envelope and pitch sweep").size(10.5).color(theme::TEXT_DIM));
            });
            graph(ui, track, device, session);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, label) in [(kick::SUB_LEVEL, "Level"), (kick::PITCH, "Pitch"), (kick::SHAPE, "Shape"), (kick::ATTACK, "Attack"), (kick::HOLD, "Hold"), (kick::DECAY, "Decay"), (kick::CURVE, "Curve")] {
                    knob(ui, track, device, i, label, AMP, session);
                }
                for (i, label) in [(kick::SWEEP, "Sweep"), (kick::SWEEP_TIME, "Time"), (kick::SWEEP_CURVE, "Bend")] {
                    knob(ui, track, device, i, label, PITCH, session);
                }
            });
            ui.horizontal(|ui| {
                toggle(ui, track, device, kick::KEY_TRACK, "K", AMP);
                ui.label(RichText::new("Follow notes (key track from C1)").size(10.5).color(theme::TEXT_DIM));
            });
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            panel(ui, 290.0, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("CLICK").strong().size(12.0).color(theme::TEXT));
                    ui.add_space(ui.available_width() - 196.0);
                    choice(ui, track, device, kick::CLICK_TYPE, &kick::CLICKS, CLICK);
                });
                click_preview(ui, track, device);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (i, label) in [(kick::CLICK_LEVEL, "Level"), (kick::CLICK_DECAY, "Decay"), (kick::CLICK_TONE, "Tone")] {
                        knob(ui, track, device, i, label, CLICK, session);
                    }
                });
            });
            panel(ui, 290.0, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("EFFECTS").strong().size(12.0).color(theme::TEXT));
                    ui.add_space(ui.available_width() - 130.0);
                    choice(ui, track, device, kick::DRIVE_MODE, &kick::DRIVES, FX);
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (i, label) in [(kick::DRIVE, "Drive"), (kick::CRUSH, "Crush"), (kick::TONE, "Tone")] {
                        knob(ui, track, device, i, label, FX, session);
                    }
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (i, label) in [(kick::VELOCITY, "Velocity"), (kick::OUTPUT, "Output")] {
                        knob(ui, track, device, i, label, theme::TEXT_DIM, session);
                    }
                });
            });
        });
    });
}
