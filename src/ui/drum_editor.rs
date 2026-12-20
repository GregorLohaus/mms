//! The Drum Synth's editor: the hit drawn with each part's envelope over it, then a card of knobs
//! for each part, the model's with the shape struck and the modes it rings in.

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::synth_editor::{choice, knob};
use super::theme;
use super::widgets::{Table, block, block_in_row};
use crate::audio::drum::{envelopes, hit, length, model_strike};
use crate::audio::modal;
use crate::audio_data::AudioBuffer;
use crate::model::{Track, Uid, drum};
use crate::session::Session;

const RATE: f32 = 24000.0;
/// Four cards across, each edge shared with the next.
const GRAPH_W: f32 = CARD_W * 5.0 - 4.0;
const GRAPH_H: f32 = 140.0;
const CARD_W: f32 = 222.0;

fn tone_color() -> Color32 {
    theme::accent()
}

fn noise_color() -> Color32 {
    theme::clip_loop()
}

fn metal_color() -> Color32 {
    theme::violet()
}

fn model_color() -> Color32 {
    theme::live()
}

fn values(track: &Track, device: Uid) -> Vec<f32> {
    track.devices.iter().find(|d| d.id == device).map_or_else(Vec::new, |d| d.params.iter().map(|p| p.denormalize(p.value)).collect())
}

/// The hit rendered for display, kept until a parameter changes.
fn cached_hit(ui: &Ui, device: Uid, params: &[f32], seconds: f32) -> Arc<AudioBuffer> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    seconds.to_bits().hash(&mut h);
    for v in params {
        v.to_bits().hash(&mut h);
    }
    let hash = h.finish();
    let id = egui::Id::new(("drum_hit", device));
    if let Some((k, buffer)) = ui.ctx().data(|d| d.get_temp::<(u64, Arc<AudioBuffer>)>(id))
        && k == hash
    {
        return buffer;
    }
    let (l, r) = hit(params, seconds, RATE);
    let buffer = Arc::new(AudioBuffer::new(RATE as u32, l, r));
    ui.ctx().data_mut(|d| d.insert_temp(id, (hash, buffer.clone())));
    buffer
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
    let buffer = cached_hit(ui, device, &params, span);
    // Drawn by the GPU in waveforms' colours, as clips are, at whatever zoom square-root time puts
    // each part of it.
    let samples_at = |x: f32| if (plot.left()..=plot.right()).contains(&x) { (t_at(x) * RATE) as f64 } else { f64::NAN };
    super::preview::paint_columns(&painter, plot, &buffer, &samples_at, track.color);
    painter.line_segment([pos2(plot.left(), mid), pos2(plot.right(), mid)], Stroke::new(1.0_f32, theme::grid_beat()));
    for (k, color) in [tone_color(), noise_color(), metal_color(), model_color()].into_iter().enumerate() {
        if envelopes(&params, 0.001)[k] <= 0.0 {
            continue;
        }
        let line: Vec<Pos2> = (0..=plot.width() as usize).step_by(2).map(|c| {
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
    let legend = [("Tone", tone_color()), ("Noise", noise_color()), ("Metal", metal_color()), ("Model", model_color())];
    let mut at = rect.right_top() + vec2(-6.0, 4.0);
    for (name, color) in legend.iter().rev() {
        let galley = painter.layout_no_wrap(name.to_string(), FontId::proportional(10.0), *color);
        at.x -= galley.size().x;
        painter.galley(at, galley, *color);
        at.x -= 10.0;
    }
}

/// The model's shape with where it is struck, and the modes the strike sets ringing: each a line at
/// its frequency (from 20 Hz to 20 kHz), as tall as it starts out loud (down to 48 dB under the
/// loudest), fainter the sooner it dies away.
fn model_picture(ui: &mut Ui, track: &Track, device: Uid) {
    let params = values(track, device);
    let strike = model_strike(&params);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::bg());
    let color = model_color();
    let outline = Stroke::new(1.2_f32, color.gamma_multiply(0.8));
    let icon = egui::Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(52.0, 52.0));
    // The shape, and where on it it is struck.
    let shape = match strike.shape {
        modal::Shape::Membrane => {
            painter.circle_stroke(icon.center(), icon.width() / 2.0, outline);
            icon
        }
        modal::Shape::Plate => {
            let plate = egui::Rect::from_center_size(icon.center(), vec2(icon.width(), icon.width() / 1.618));
            painter.rect_stroke(plate, 0.0, outline, egui::StrokeKind::Middle);
            plate
        }
        modal::Shape::Bar => {
            let bar = egui::Rect::from_center_size(icon.center(), vec2(icon.width(), 9.0));
            painter.rect_stroke(bar, 1.5, outline, egui::StrokeKind::Middle);
            bar
        }
        modal::Shape::Shell => {
            // A drum seen from the side: its shell under its head.
            let shell = egui::Rect::from_center_size(icon.center(), vec2(icon.width(), icon.width() * 0.7));
            painter.rect_stroke(shell, 0.0, outline, egui::StrokeKind::Middle);
            painter.line_segment([shell.left_top() + vec2(0.0, 6.0), shell.right_top() + vec2(0.0, 6.0)], outline);
            shell
        }
        modal::Shape::Bell => {
            let (c, w) = (icon.center(), icon.width());
            painter.add(egui::Shape::closed_line(vec![c + vec2(-w * 0.18, -w * 0.5), c + vec2(w * 0.18, -w * 0.5), c + vec2(w * 0.28, w * 0.15), c + vec2(w * 0.5, w * 0.45), c + vec2(-w * 0.5, w * 0.45), c + vec2(-w * 0.28, w * 0.15)], outline));
            icon
        }
        modal::Shape::Bowl => {
            let (c, w) = (icon.center(), icon.width());
            painter.add(egui::Shape::closed_line(vec![c + vec2(-w * 0.5, -w * 0.2), c + vec2(w * 0.5, -w * 0.2), c + vec2(w * 0.3, w * 0.45), c + vec2(-w * 0.3, w * 0.45)], outline));
            icon
        }
    };
    let (x, y) = modal::place(strike.shape, strike.position);
    painter.circle_filled(pos2(shape.left() + x as f32 * shape.width(), shape.top() + y as f32 * shape.height()), 3.0, color);
    // The modes, on a log scale of frequency.
    let lines = egui::Rect::from_min_max(pos2(icon.right() + 10.0, rect.top() + 6.0), pos2(rect.right() - 6.0, rect.bottom() - 12.0));
    let x_of = |hz: f64| lines.left() + ((hz / 20.0).log10() / 3.0) as f32 * lines.width();
    for hz in [100.0, 1000.0, 10000.0] {
        painter.line_segment([pos2(x_of(hz), lines.top()), pos2(x_of(hz), lines.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
        let label = if hz < 1000.0 { format!("{hz:.0}") } else { format!("{:.0}k", hz / 1000.0) };
        painter.text(pos2(x_of(hz), rect.bottom() - 1.0), Align2::CENTER_BOTTOM, label, FontId::proportional(9.0), theme::text_dim());
    }
    for (hz, level, ring) in modal::heard(&strike) {
        let db = 20.0 * level.max(1e-6).log10();
        let tall = ((db + 48.0) / 48.0).clamp(0.0, 1.0) as f32;
        if tall > 0.0 && hz >= 20.0 {
            let x = x_of(hz);
            painter.line_segment([pos2(x, lines.bottom()), pos2(x, lines.bottom() - tall * lines.height())], Stroke::new(1.2_f32, color.gamma_multiply(0.2 + 0.8 * ring as f32)));
        }
    }
}

fn knobs(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, color: Color32, list: &[(usize, &str)]) {
    table.grid(list.len(), |ui, k| knob(ui, track, device, list[k].0, list[k].1, color, session));
}

/// Takes `path` as the drum's sample layer.
fn load_sample(track: &mut Track, device: Uid, path: std::path::PathBuf) {
    if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
        if d.samples.is_empty() {
            d.samples.push(None);
        }
        let mut media = crate::model::MediaRef::default();
        media.set_path(path);
        d.samples[0] = Some(media);
        if let Some(p) = d.params.get_mut(drum::SAMPLE_LEVEL)
            && p.value == 0.0
        {
            p.value = p.normalize(70.0);
        }
    }
}

pub fn body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session) {
    block(ui, GRAPH_W, |table| table.area(|ui| graph(ui, track, device)));
    let row = |n: u32| egui::Id::new(("drum_row", device, n));
    let playhead = session.transport.playhead;
    ui.horizontal_top(|ui| {
        let color = tone_color();
        block_in_row(ui, CARD_W, row(0), |table| {
            table.heading_with("Tone", |ui| {
                choice(ui, track, device, drum::WAVE, &drum::WAVES, color);
            });
            knobs(table, track, device, session, color, &[(drum::TONE_LEVEL, "Level"), (drum::PITCH, "Pitch"), (drum::TONE_DECAY, "Decay"), (drum::OVERTONE, "Overtone"), (drum::OVERTONE_LEVEL, "Ring"), (drum::FM, "FM"), (drum::SWEEP, "Sweep"), (drum::SWEEP_TIME, "Sweep Time"), (drum::BEND, "Bend"), (drum::BEND_TIME, "Bend Time")]);
            table.note("FM lets the overtone bend the tone's wave; Bend is a second pitch fall under the Sweep, slower");
        });
        let color = noise_color();
        block_in_row(ui, CARD_W, row(0), |table| {
            table.heading_with("Noise", |ui| {
                choice(ui, track, device, drum::NOISE_TYPE, &drum::NOISES, color);
            });
            table.line(|ui| {
                choice(ui, track, device, drum::NOISE_FILTER, &drum::FILTERS, color);
            });
            table.heading_with("Slope", |ui| {
                choice(ui, track, device, drum::NOISE_POLES, &drum::POLES, color);
            });
            knobs(table, track, device, session, color, &[(drum::NOISE_LEVEL, "Level"), (drum::NOISE_CUTOFF, "Cutoff"), (drum::NOISE_DECAY, "Decay"), (drum::NOISE_RESO, "Reso"), (drum::NOISE_ENV, "Cutoff Env"), (drum::NOISE_ENV_TIME, "Env Time"), (drum::BURSTS, "Bursts"), (drum::BURST_GAP, "Gap")]);
            table.note("Cutoff Env moves the cutoff up or down at the hit, falling back over its time");
        });
        let color = metal_color();
        block_in_row(ui, CARD_W, row(0), |table| {
            table.heading_with("Metal", |ui| {
                choice(ui, track, device, drum::METAL_TYPE, &drum::METALS, color);
            });
            knobs(table, track, device, session, color, &[(drum::METAL_LEVEL, "Level"), (drum::METAL_PITCH, "Pitch"), (drum::METAL_DECAY, "Decay"), (drum::METAL_TONE, "Tone"), (drum::METAL_SWEEP, "Sweep"), (drum::METAL_SWEEP_TIME, "Sweep Time")]);
            let kind = super::synth_editor::value(track, device, drum::METAL_TYPE, playhead).round() as usize;
            let about = match kind {
                1 => "The six squares multiplied in pairs: denser and clangier",
                2 => "Two of the squares through a band-pass, as an 808's cowbell",
                _ => "Six square waves, as an 808's cymbal and hats",
            };
            table.note(about);
        });
        let color = model_color();
        block_in_row(ui, CARD_W, row(0), |table| {
            table.heading("Model");
            table.line(|ui| {
                choice(ui, track, device, drum::MODEL_TYPE, &drum::MODELS, color);
            });
            table.area(|ui| model_picture(ui, track, device));
            knobs(table, track, device, session, color, &[(drum::MODEL_LEVEL, "Level"), (drum::MODEL_PITCH, "Pitch"), (drum::MODEL_DECAY, "Decay"), (drum::MODEL_DAMPING, "Damping"), (drum::MODEL_POSITION, "Position"), (drum::MODEL_HARDNESS, "Hardness"), (drum::MODEL_TENSION, "Tension"), (drum::MODEL_SNARES, "Snares"), (drum::WASH, "Wash")]);
            table.note("Struck from its middle (Position 0) to its edge; fainter lines die sooner. Wash is noise driving every mode, a cymbal's sizzle");
        });
        let color = theme::clip_loop();
        block_in_row(ui, CARD_W, row(0), |table| {
            table.heading("Sample");
            table.line(|ui| {
                if super::widgets::segment(ui, false, "Load…").on_hover_text("A one-shot played over the rest of the hit, with the note").clicked()
                    && let Some(path) = rfd::FileDialog::new().add_filter("Audio", &["wav", "aif", "aiff", "flac", "mp3", "ogg"]).set_title("Load a sample").pick_file()
                {
                    load_sample(track, device, path);
                    session.action_label = Some("Load Sample".into());
                }
                let name = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.first()).and_then(|m| m.as_ref()).and_then(|m| m.path.as_deref()).map_or("No sample".to_string(), |p| p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()));
                ui.add_space(8.0);
                super::widgets::caption(ui, name);
            });
            knobs(table, track, device, session, color, &[(drum::SAMPLE_LEVEL, "Level"), (drum::SAMPLE_PITCH, "Pitch"), (drum::SAMPLE_START, "Start"), (drum::SAMPLE_DECAY, "Decay")]);
            table.note("Layered over the synthesis: a real transient under a synthesized body. Played whole for a few decays, then fading over one");
        });
    });
    ui.horizontal_top(|ui| {
        let color = theme::solo();
        block_in_row(ui, CARD_W, row(1), |table| {
            table.heading("Click");
            knobs(table, track, device, session, color, &[(drum::CLICK_LEVEL, "Level"), (drum::CLICK_TONE, "Tone")]);
        });
        let color = theme::text_dim();
        block_in_row(ui, CARD_W, row(1), |table| {
            table.heading("Play");
            knobs(table, track, device, session, color, &[(drum::TUNE, "Tune"), (drum::KEY_TRACK, "Key Track"), (drum::LENGTH, "Length"), (drum::ATTACK, "Attack"), (drum::FLAM, "Flam"), (drum::FLAM_TIME, "Flam Time"), (drum::VARIATION, "Variation")]);
            table.note("C3 plays the drum as it is; Key Track moves it with the note. Attack is every part's; Flam is a softer hit before the hit; Variation wanders each hit's pitch, level and cutoff");
        });
        block_in_row(ui, CARD_W, row(1), |table| {
            table.heading("Velocity");
            knobs(table, track, device, session, color, &[(drum::VELOCITY, "Level"), (drum::VEL_SWEEP, "Sweep"), (drum::VEL_NOISE, "Noise"), (drum::VEL_CUTOFF, "Cutoff"), (drum::VEL_DRIVE, "Drive")]);
            table.note("What a soft hit loses: level, pitch sweep, noise, its brightness (two octaves at full) and drive");
        });
        block_in_row(ui, CARD_W, row(1), |table| {
            table.heading_with("Output", |ui| {
                choice(ui, track, device, drum::DRIVE_TYPE, &drum::DRIVES, theme::accent());
            });
            knobs(table, track, device, session, color, &[(drum::DRIVE, "Drive"), (drum::TONE, "Tone"), (drum::WIDTH, "Width"), (drum::OUTPUT, "Output")]);
            for (index, label) in [(drum::CHOKE, "Choke"), (drum::GATE, "Gate")] {
                table.row(label, |ui| {
                    choice(ui, track, device, index, &["Off", "On"], theme::accent());
                });
            }
            table.note("Soft rounds, Hard clips, Fold turns the wave back, Crush drops bits; Tone tilts the highs against the lows into it. Choke cuts off the hit before; with Gate a hit ends Release after its note");
            let gated = super::synth_editor::value(track, device, drum::GATE, playhead) >= 0.5;
            if gated {
                knobs(table, track, device, session, color, &[(drum::RELEASE, "Release")]);
            }
        });
    });
}
