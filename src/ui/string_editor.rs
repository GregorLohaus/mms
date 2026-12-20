//! The String Synth's editor: one note drawn as it sounds, the string with where it is played and
//! the harmonics that leaves, then a card of knobs for what plays it, the string, its body and how
//! it plays.

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Sense, Stroke, Ui, pos2, vec2};

use super::synth_editor::{choice, knob};
use super::theme;
use super::widgets::{Table, block, block_in_row};
use crate::audio::strings::{MIC_SPREAD, length, preview};
use crate::audio_data::AudioBuffer;
use crate::model::{Track, Uid, strings as s};
use crate::session::Session;

/// The rate a note is drawn from: plenty for a picture.
const RATE: f32 = 24000.0;
const CARD_W: f32 = 222.0;
/// Five cards across, each edge shared with the next.
const GRAPH_W: f32 = CARD_W * 5.0 - 4.0;
const GRAPH_H: f32 = 140.0;
const STRING_H: f32 = 54.0;

fn values(track: &Track, device: Uid) -> Vec<f32> {
    track.devices.iter().find(|d| d.id == device).map_or_else(Vec::new, |d| d.params.iter().map(|p| p.denormalize(p.value)).collect())
}

/// The note rendered for display, kept until a parameter changes.
fn cached_note(ui: &Ui, device: Uid, params: &[f32], seconds: f32) -> Arc<AudioBuffer> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    seconds.to_bits().hash(&mut h);
    for v in params {
        v.to_bits().hash(&mut h);
    }
    let hash = h.finish();
    let id = egui::Id::new(("string_note", device));
    if let Some((k, buffer)) = ui.ctx().data(|d| d.get_temp::<(u64, Arc<AudioBuffer>)>(id))
        && k == hash
    {
        return buffer;
    }
    let (l, r) = preview(params, seconds, RATE);
    let buffer = Arc::new(AudioBuffer::new(RATE as u32, l, r));
    ui.ctx().data_mut(|d| d.insert_temp(id, (hash, buffer.clone())));
    buffer
}

/// One note at C3 as it sounds, drawn by the GPU as clips are, its time on a square-root scale so
/// the attack has room.
fn graph(ui: &mut Ui, track: &Track, device: Uid) {
    let params = values(track, device);
    let (rect, _) = ui.allocate_exact_size(vec2(GRAPH_W, GRAPH_H), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::bg());
    let plot = rect.shrink2(vec2(10.0, 12.0));
    let span = [0.2, 0.5, 1.0, 1.5, 2.0, 3.0, 5.0, 8.0, 12.0].into_iter().find(|s| *s >= length(&params) * 1.05).unwrap_or(12.0);
    let x = |t: f32| plot.left() + (t / span).sqrt().min(1.0) * plot.width();
    let t_at = |px: f32| ((px - plot.left()) / plot.width()).powi(2) * span;
    let buffer = cached_note(ui, device, &params, span);
    let samples_at = |px: f32| if (plot.left()..=plot.right()).contains(&px) { (t_at(px) * RATE) as f64 } else { f64::NAN };
    super::preview::paint_columns(&painter, plot, &buffer, &samples_at, track.color);
    painter.line_segment([pos2(plot.left(), plot.center().y), pos2(plot.right(), plot.center().y)], Stroke::new(1.0_f32, theme::grid_beat()));
    let bowed = params.get(s::EXCITER).is_some_and(|e| e.round() as usize == s::BOW);
    if bowed {
        // Where the bow lifts.
        painter.line_segment([pos2(x(1.0), plot.top()), pos2(x(1.0), plot.bottom())], Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(0.5)));
    }
    let label = |t: f32| if t < 1.0 { format!("{:.0} ms", t * 1000.0) } else { format!("{t:.1} s") };
    for t in [span * 0.1, span * 0.4, span] {
        painter.text(pos2(x(t), rect.bottom() - 2.0), Align2::CENTER_BOTTOM, label(t), FontId::proportional(9.5), theme::text_dim());
    }
    let title = if bowed { "One note at C3, bowed for a second" } else { "One note at C3" };
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, title, FontId::proportional(10.0), theme::text_dim());
}

/// The string from its nut to its bridge with where it is played and where its microphones listen,
/// and the first harmonics where it is played leaves it: a place a harmonic doesn't move at sounds
/// none of it.
fn string_picture(ui: &mut Ui, track: &Track, device: Uid, color: Color32) {
    let params = values(track, device);
    let (rect, _) = ui.allocate_exact_size(vec2(GRAPH_W, STRING_H), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::bg());
    let exciter = params.get(s::EXCITER).map_or(0, |e| e.round() as usize);
    let position = params.get(s::POSITION).map_or(0.13, |p| p / 100.0).clamp(0.02, 0.5);
    // The string, nut to the left, bridge to the right.
    let (left, right) = (rect.left() + 46.0, rect.left() + rect.width() * 0.55);
    let y = rect.center().y;
    painter.line_segment([pos2(left, y), pos2(right, y)], Stroke::new(1.5_f32, theme::text_dim()));
    for (at, name, align) in [(left, "nut", Align2::RIGHT_CENTER), (right, "bridge", Align2::LEFT_CENTER)] {
        painter.line_segment([pos2(at, y - 9.0), pos2(at, y + 9.0)], Stroke::new(2.5_f32, theme::text_dim()));
        let gap = if align == Align2::RIGHT_CENTER { -6.0 } else { 6.0 };
        painter.text(pos2(at + gap, y), align, name, FontId::proportional(9.5), theme::text_dim());
    }
    // The microphones, left and right, under the string.
    let width = params.get(s::MIC_WIDTH).map_or(0.5, |w| w / 100.0) as f64;
    let mic = params.get(s::MIC_POSITION).map_or(0.3, |p| p / 100.0) as f64;
    for (name, at) in [("L", mic * (1.0 - MIC_SPREAD * width)), ("R", (mic * (1.0 + MIC_SPREAD * width)).min(0.95))] {
        let x = right - at as f32 * (right - left);
        painter.line_segment([pos2(x, y + 4.0), pos2(x, y + 12.0)], Stroke::new(1.0_f32, theme::violet()));
        painter.circle_filled(pos2(x, y + 15.0), 4.0, theme::violet());
        painter.text(pos2(x, y + 15.0), Align2::CENTER_CENTER, name, FontId::proportional(7.5), theme::contrast_text(theme::violet()));
    }
    // A light touch at a node, from the nut.
    if let Some(touch) = params.get(s::TOUCH).and_then(|t| [0.5, 1.0 / 3.0, 0.25].get((t.round() as usize).wrapping_sub(1)).copied()) {
        let x = left + touch * (right - left);
        painter.circle_stroke(pos2(x, y - 8.0), 4.0, Stroke::new(1.5_f32, theme::text_dim()));
        painter.line_segment([pos2(x, y - 4.0), pos2(x, y)], Stroke::new(1.5_f32, theme::text_dim()));
    }
    let at = right - position * (right - left);
    let stroke = Stroke::new(2.0_f32, color);
    match exciter {
        s::BOW => {
            painter.line_segment([pos2(at - 6.0, y - 16.0), pos2(at + 6.0, y + 16.0)], stroke);
        }
        s::STRIKE => {
            painter.line_segment([pos2(at, y - 7.0), pos2(at + 10.0, y - 20.0)], stroke);
            painter.circle_filled(pos2(at, y - 6.0), 4.0, color);
        }
        _ => {
            painter.add(egui::Shape::convex_polygon(vec![pos2(at, y - 2.0), pos2(at - 5.0, y - 13.0), pos2(at + 5.0, y - 13.0)], color, Stroke::NONE));
        }
    }
    // Its first harmonics as it leaves them: each as much as the place moves it, a pluck's falling
    // with their number, a strike's and a bow's less so.
    let bars = egui::Rect::from_min_max(pos2(right + 40.0, rect.top() + 8.0), pos2(rect.right() - 10.0, rect.bottom() - 14.0));
    let count = 16;
    let width = bars.width() / count as f32;
    let fall = if exciter == s::PLUCK { 1.0 } else { 0.5 };
    for n in 1..=count {
        let level = ((n as f32 * std::f32::consts::PI * position).sin().abs() / (n as f32).powf(fall)).min(1.0);
        let db = 20.0 * level.max(1e-4).log10();
        let tall = ((db + 36.0) / 36.0).clamp(0.0, 1.0);
        let x0 = bars.left() + (n - 1) as f32 * width;
        let bar = egui::Rect::from_min_max(pos2(x0 + 1.0, bars.bottom() - tall * bars.height()), pos2(x0 + width - 1.0, bars.bottom()));
        painter.rect_filled(bar, 0.0, color.gamma_multiply(0.75));
    }
    painter.text(pos2(bars.left(), rect.bottom() - 2.0), Align2::LEFT_BOTTOM, "its harmonics, 1 to 16", FontId::proportional(9.0), theme::text_dim());
}

fn knobs(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, color: Color32, list: &[(usize, &str)]) {
    table.grid(list.len(), |ui, k| knob(ui, track, device, list[k].0, list[k].1, color, session));
}

/// Takes `path` as the device's sampled body and sets the body to Sample.
fn load_body(track: &mut Track, device: Uid, path: std::path::PathBuf) {
    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
        if d.samples.is_empty() {
            d.samples.push(None);
        }
        let mut media = crate::model::MediaRef::default();
        media.set_path(path);
        d.samples[0] = Some(media);
        if let Some(p) = d.params.get_mut(s::BODY) {
            p.value = p.normalize(s::SAMPLE_BODY as f32);
        }
    }
}

pub fn body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    let color = theme::accent();
    block(ui, GRAPH_W, |table| {
        table.area(|ui| graph(ui, track, device));
        table.area(|ui| string_picture(ui, track, device, color));
    });
    let row = egui::Id::new(("string_row", device));
    let playhead = session.transport.playhead;
    let exciter = super::synth_editor::value(track, device, s::EXCITER, playhead).round() as usize;
    let body_kind = super::synth_editor::value(track, device, s::BODY, playhead).round() as usize;
    ui.horizontal_top(|ui| {
        block_in_row(ui, CARD_W, row, |table| {
            table.heading_with("Exciter", |ui| {
                choice(ui, track, device, s::EXCITER, &s::EXCITERS, color);
            });
            if exciter == s::BOW {
                knobs(table, track, device, session, color, &[(s::PRESSURE, "Pressure"), (s::BOW_ATTACK, "Attack"), (s::NOISE, "Hair")]);
                table.note("The bow sticks to the string and slips; pressing harder grinds, and its hair rasps, more before it is up to speed. A note's pressure draws the bow faster");
            } else {
                knobs(table, track, device, session, color, &[(s::HARDNESS, "Hardness"), (s::TENSION, "Tension"), (s::NOISE, "Scrape")]);
                table.note("A harder pick or hammer is brighter, not louder; a softer note is rounder. Tension starts a hard note sharp, settling as it rings down; Scrape is the pick's");
            }
        });
        let string = theme::clip_loop();
        block_in_row(ui, CARD_W, row, |table| {
            table.heading("String");
            knobs(table, track, device, session, string, &[(s::POSITION, "Position"), (s::DECAY, "Decay"), (s::DAMPING, "Damping"), (s::RELEASE, "Release"), (s::STIFFNESS, "Stiffness"), (s::FINGER, "Finger")]);
            table.heading_with("Touch", |ui| {
                choice(ui, track, device, s::TOUCH, &s::TOUCHES, string);
            });
            table.note("Position from the bridge; Decay is its lowest harmonic's, Damping takes the highs sooner. Stiffness stretches the upper partials sharp, as a piano's; Finger dulls the nut end, as on a fretless; a Touch at a node sounds that harmonic");
        });
        block_in_row(ui, CARD_W, row, |table| {
            table.heading("Strings");
            knobs(table, track, device, session, string, &[(s::STRINGS, "Strings"), (s::DETUNE, "Detune"), (s::SYMPATHY, "Sympathy")]);
            table.note("Up to three strings a note, a little apart in tune, so they beat as a piano's do; Sympathy lets the sounding strings set each other ringing through the bridge");
        });
        let body = theme::violet();
        block_in_row(ui, CARD_W, row, |table| {
            table.heading("Body");
            table.line(|ui| {
                choice(ui, track, device, s::BODY, &s::BODIES, body);
            });
            if body_kind == s::SAMPLE_BODY {
                table.line(|ui| {
                    if super::widgets::segment(ui, false, "Load…").on_hover_text("An impulse response of a body: its sound played for every sound that reaches the bridge, a partition late").clicked()
                        && let Some(path) = rfd::FileDialog::new().add_filter("Audio", &["wav", "aif", "aiff", "flac", "mp3", "ogg"]).set_title("Load a body").pick_file()
                    {
                        load_body(track, device, path);
                        session.action_label = Some("Load Body".into());
                    }
                    let name = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.first()).and_then(|m| m.as_ref()).and_then(|m| m.path.as_deref()).map_or("No sample".to_string(), |p| p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()));
                    ui.add_space(8.0);
                    super::widgets::caption(ui, name);
                });
            }
            knobs(table, track, device, session, body, &[(s::BODY_AMOUNT, "Amount")]);
            table.heading("Mics");
            knobs(table, track, device, session, body, &[(s::MIC_POSITION, "Position"), (s::MIC_WIDTH, "Width"), (s::MIC_MIX, "Mix")]);
            table.note("Two on the string, left and right, either side of their Position; Mix is them against the body");
        });
        let play = theme::text_dim();
        block_in_row(ui, CARD_W, row, |table| {
            table.heading_with("Play", |ui| {
                choice(ui, track, device, s::VOICES, &s::VOICE_MODES, play);
            });
            knobs(table, track, device, session, play, &[(s::GLIDE, "Glide"), (s::VIBRATO, "Vibrato"), (s::VIBRATO_RATE, "Rate"), (s::STRUM, "Strum"), (s::TUNE, "Tune"), (s::VELOCITY, "Velocity"), (s::VOLUME, "Volume")]);
            table.note("Mono and Legato play one note, a new one retuning the string over the Glide: a slurred pluck is a hammer-on, a slurred bow goes on bowing (Mono plucks or bows again). Vibrato comes in after the onset; Strum spreads a chord's notes, low to high");
            super::synth_editor::mpe(table, track, device, session);
        });
    });
}
