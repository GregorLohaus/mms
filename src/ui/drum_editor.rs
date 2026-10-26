//! The Drum Synth's editor: the hit drawn with each part's envelope over it, then a card of knobs
//! for each part.

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::synth_editor::{choice, knob, row_panel};
use super::theme;
use crate::audio::drum::{envelopes, length, preview};
use crate::model::{Track, Uid, drum};
use crate::session::Session;

const RATE: f32 = 24000.0;
const GRAPH_W: f32 = 664.0;
const GRAPH_H: f32 = 140.0;
const CARD_W: f32 = 200.0;

fn tone_color() -> Color32 {
    theme::accent()
}

fn noise_color() -> Color32 {
    theme::clip_loop()
}

fn metal_color() -> Color32 {
    theme::violet()
}

fn values(track: &Track, device: Uid) -> Vec<f32> {
    track.devices.iter().find(|d| d.id == device).map_or_else(Vec::new, |d| d.params.iter().map(|p| p.denormalize(p.value)).collect())
}

/// The hit rendered for display, kept until a parameter changes.
fn cached_hit(ui: &Ui, device: Uid, params: &[f32], seconds: f32) -> Arc<Vec<f32>> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    seconds.to_bits().hash(&mut h);
    for v in params {
        v.to_bits().hash(&mut h);
    }
    let hash = h.finish();
    let id = egui::Id::new(("drum_hit", device));
    if let Some((k, hit)) = ui.ctx().data(|d| d.get_temp::<(u64, Arc<Vec<f32>>)>(id))
        && k == hash
    {
        return hit;
    }
    let hit = Arc::new(preview(params, seconds, RATE));
    ui.ctx().data_mut(|d| d.insert_temp(id, (hash, hit.clone())));
    hit
}

/// The hit as it sounds at its own pitch, and each part's envelope over it.
fn graph(ui: &mut Ui, track: &Track, device: Uid) {
    let params = values(track, device);
    let (rect, _) = ui.allocate_exact_size(vec2(GRAPH_W, GRAPH_H), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::bg());
    let plot = rect.shrink2(vec2(10.0, 12.0));
    let span = [0.1, 0.2, 0.3, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 5.0, 8.0].into_iter().find(|s| *s >= length(&params) * 1.1).unwrap_or(8.0);
    // Square-root time, so the attack has room and a long tail still fits.
    let x = |t: f32| plot.left() + (t / span).sqrt().min(1.0) * plot.width();
    let t_at = |px: f32| ((px - plot.left()) / plot.width()).powi(2) * span;
    let mid = plot.center().y;
    let hit = cached_hit(ui, device, &params, span);
    let columns = plot.width() as usize;
    let mut upper = Vec::with_capacity(columns);
    for c in 0..columns {
        let (a, b) = (t_at(plot.left() + c as f32), t_at(plot.left() + c as f32 + 1.0));
        let (i, j) = ((a * RATE) as usize, ((b * RATE) as usize).max((a * RATE) as usize + 1));
        let peak = hit.get(i..j.min(hit.len())).map_or(0.0, |s| s.iter().fold(0.0f32, |m, v| m.max(v.abs())));
        upper.push(pos2(plot.left() + c as f32, mid - peak.min(1.0) * plot.height() * 0.5));
    }
    let wave = theme::text_dim().gamma_multiply(0.35);
    for p in &upper {
        painter.line_segment([*p, pos2(p.x, 2.0 * mid - p.y)], Stroke::new(1.0_f32, wave));
    }
    painter.line_segment([pos2(plot.left(), mid), pos2(plot.right(), mid)], Stroke::new(1.0_f32, theme::grid_beat()));
    for (k, color) in [tone_color(), noise_color(), metal_color()].into_iter().enumerate() {
        if envelopes(&params, 0.001)[k] <= 0.0 {
            continue;
        }
        let line: Vec<Pos2> = (0..=columns).step_by(2).map(|c| {
            let px = plot.left() + c as f32;
            pos2(px, plot.bottom() - envelopes(&params, t_at(px))[k].min(1.0) * plot.height())
        }).collect();
        painter.add(Shape::line(line, Stroke::new(1.6_f32, color)));
    }
    let label = |t: f32| if t < 1.0 { format!("{:.0} ms", t * 1000.0) } else { format!("{t:.1} s") };
    for t in [span * 0.1, span * 0.4, span] {
        painter.text(pos2(x(t), rect.bottom() - 2.0), Align2::CENTER_BOTTOM, label(t), FontId::proportional(9.5), theme::text_dim());
    }
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, "One hit at C3", FontId::proportional(10.0), theme::text_dim());
    let legend = [("Tone", tone_color()), ("Noise", noise_color()), ("Metal", metal_color())];
    let mut at = rect.right_top() + vec2(-6.0, 4.0);
    for (name, color) in legend.iter().rev() {
        let galley = painter.layout_no_wrap(name.to_string(), FontId::proportional(10.0), *color);
        at.x -= galley.size().x;
        painter.galley(at, galley, *color);
        at.x -= 10.0;
    }
}

fn knobs(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, color: Color32, list: &[(usize, &str)]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        for (i, label) in list {
            knob(ui, track, device, *i, label, color, session);
        }
    });
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).strong().size(12.0).color(theme::text()));
}

pub fn body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    graph(ui, track, device);
    let row = |n: u32| egui::Id::new(("drum_row", device, n));
    ui.horizontal_top(|ui| {
        let color = tone_color();
        row_panel(ui, CARD_W, row(0), |ui| {
            ui.horizontal(|ui| {
                title(ui, "TONE");
                choice(ui, track, device, drum::WAVE, &drum::WAVES, color);
            });
            knobs(ui, track, device, session, color, &[(drum::TONE_LEVEL, "Level"), (drum::PITCH, "Pitch"), (drum::TONE_DECAY, "Decay"), (drum::OVERTONE, "Overtone"), (drum::OVERTONE_LEVEL, "Ring"), (drum::SWEEP, "Sweep"), (drum::SWEEP_TIME, "Sweep Time")]);
        });
        let color = noise_color();
        row_panel(ui, CARD_W, row(0), |ui| {
            title(ui, "NOISE");
            choice(ui, track, device, drum::NOISE_FILTER, &drum::FILTERS, color);
            knobs(ui, track, device, session, color, &[(drum::NOISE_LEVEL, "Level"), (drum::NOISE_CUTOFF, "Cutoff"), (drum::NOISE_DECAY, "Decay"), (drum::NOISE_RESO, "Reso"), (drum::BURSTS, "Bursts"), (drum::BURST_GAP, "Gap")]);
        });
        let color = metal_color();
        row_panel(ui, CARD_W, row(0), |ui| {
            title(ui, "METAL");
            knobs(ui, track, device, session, color, &[(drum::METAL_LEVEL, "Level"), (drum::METAL_PITCH, "Pitch"), (drum::METAL_DECAY, "Decay"), (drum::METAL_TONE, "Tone")]);
            ui.label(RichText::new("Six square waves, as an 808's cymbal and hats").size(10.0).color(theme::text_dim()));
        });
    });
    ui.horizontal_top(|ui| {
        let color = theme::solo();
        row_panel(ui, CARD_W, row(1), |ui| {
            title(ui, "CLICK");
            knobs(ui, track, device, session, color, &[(drum::CLICK_LEVEL, "Level"), (drum::CLICK_TONE, "Tone")]);
        });
        let color = theme::text_dim();
        row_panel(ui, CARD_W, row(1), |ui| {
            title(ui, "PLAY");
            knobs(ui, track, device, session, color, &[(drum::TUNE, "Tune"), (drum::KEY_TRACK, "Key Track"), (drum::LENGTH, "Length"), (drum::VELOCITY, "Velocity")]);
            ui.label(RichText::new("C3 plays the drum as it is; Key Track moves it with the note").size(10.0).color(theme::text_dim()));
        });
        row_panel(ui, CARD_W, row(1), |ui| {
            title(ui, "OUTPUT");
            knobs(ui, track, device, session, color, &[(drum::DRIVE, "Drive"), (drum::OUTPUT, "Output")]);
            for (index, label, tip) in [
                (drum::CHOKE, "Choke", "Each hit cuts off the one before"),
                (drum::GATE, "Gate", "A hit ends Release after its note: short notes play a closed hat, long ones an open one"),
            ] {
                ui.horizontal(|ui| {
                    ui.add_sized(vec2(44.0, 18.0), egui::Label::new(RichText::new(label).size(10.5).color(theme::text_dim()))).on_hover_text(tip);
                    choice(ui, track, device, index, &["Off", "On"], theme::accent());
                });
            }
            let gated = super::synth_editor::value(track, device, drum::GATE, session.transport.playhead) >= 0.5;
            if gated {
                knobs(ui, track, device, session, color, &[(drum::RELEASE, "Release")]);
            }
        });
    });
}
