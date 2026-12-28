//! The Wind Synth's editor: one note drawn as it sounds with the breath over it, the bore with how it
//! is blown, then a card of knobs for the instrument, the breath, the vibrato and how it plays.

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::synth_editor::{choice, knobs, mpe, value};
use super::theme;
use super::widgets::Table;
use crate::audio::winds::{length, preview};
use crate::audio_data::AudioBuffer;
use crate::model::{Track, Uid, winds as w};
use crate::session::Session;

/// The rate a note is drawn from: plenty for a picture.
const RATE: f32 = 24000.0;
/// Four cards across.
const WIDTH: f32 = 885.0;
const GRAPH_H: f32 = 140.0;
const BORE_H: f32 = 54.0;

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
    let id = egui::Id::new(("wind_note", device));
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

/// One note at C3 blown for a second, drawn by the GPU as clips are, and the breath over it.
fn graph(table: &mut Table<'_>, track: &Track, device: Uid, color: Color32) {
    let params = values(track, device);
    let (painter, graph) = table.graph("Note", GRAPH_H, Sense::hover());
    let rect = graph.rect;
    let plot = rect.shrink2(vec2(10.0, 12.0));
    let span = [1.5, 2.0, 3.0].into_iter().find(|s| *s >= length(&params) * 1.05).unwrap_or(3.0);
    let x = |t: f32| plot.left() + (t / span).min(1.0) * plot.width();
    let buffer = cached_note(table.ui(), device, &params, span);
    let samples_at = |px: f32| if (plot.left()..=plot.right()).contains(&px) { ((px - plot.left()) / plot.width() * span * RATE) as f64 } else { f64::NAN };
    super::preview::paint_samples(&painter, plot, &buffer, &samples_at, 0.0, track.color);
    painter.line_segment([pos2(plot.left(), plot.center().y), pos2(plot.right(), plot.center().y)], Stroke::new(1.0_f32, theme::grid_beat()));
    // The breath: up over the Attack, held, down over the Release once let go at a second.
    let get = |i: usize, fallback: f32| params.get(i).copied().unwrap_or(fallback);
    let (attack, release) = (get(w::ATTACK, 40.0) / 1000.0, get(w::RELEASE, 120.0) / 1000.0);
    let breath = |t: f32| if t < 1.0 { (t / attack).min(1.0) } else { ((1.0f32 / attack).min(1.0) - (t - 1.0) / release).max(0.0) };
    let line: Vec<Pos2> = (0..=plot.width() as usize).step_by(2).map(|c| {
        let t = c as f32 / plot.width() * span;
        pos2(plot.left() + c as f32, plot.bottom() - breath(t) * plot.height() * 0.9)
    }).collect();
    painter.add(Shape::line(line, Stroke::new(1.6_f32, color)));
    for t in [0.5, 1.0, span] {
        painter.text(pos2(x(t), rect.bottom() - 2.0), Align2::CENTER_BOTTOM, format!("{t:.1} s"), FontId::proportional(9.5), theme::text_dim());
    }
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, "One note at C3, blown for a second", FontId::proportional(10.0), theme::text_dim());
    painter.text(rect.right_top() + vec2(-6.0, 4.0), Align2::RIGHT_TOP, "Breath", FontId::proportional(10.0), color);
}

/// The bore from its mouthpiece to its open end, with how it is blown, and which harmonics it plays:
/// a reed's bore, closed at the reed, only its odd ones.
fn bore_picture(table: &mut Table<'_>, track: &Track, device: Uid, color: Color32) {
    let params = values(track, device);
    let (painter, graph) = table.graph("Bore", BORE_H, Sense::hover());
    let rect = graph.rect;
    let kind = params.get(w::INSTRUMENT).map_or(0, |k| k.round() as usize);
    let (left, right, y) = (rect.left() + 40.0, rect.left() + rect.width() * 0.55, rect.center().y);
    let half = 6.0;
    let outline = Stroke::new(1.5_f32, theme::text_dim());
    // The tube, flaring at a brass instrument's bell, or all along a cone.
    let flare = match kind {
        w::HORN => 17.0,
        w::TRUMPET => 13.0,
        w::SAX => 7.0,
        _ => 3.0,
    };
    let (half_end, bend) = match kind {
        w::SAX => (half + 8.0, right - 12.0),
        w::DOUBLE_REED => (half + 4.0, right - 14.0),
        w::HORN => (half + 5.0, right - 34.0),
        _ => (half, right - 30.0),
    };
    painter.line_segment([pos2(left, y - half), pos2(bend, y - half_end)], outline);
    painter.line_segment([pos2(left, y + half), pos2(bend, y + half_end)], outline);
    painter.line_segment([pos2(bend, y - half_end), pos2(right, y - half_end - flare)], outline);
    painter.line_segment([pos2(bend, y + half_end), pos2(right, y + half_end + flare)], outline);
    let stroke = Stroke::new(2.0_f32, color);
    match kind {
        w::FLUTE => {
            // Air across the embouchure hole.
            painter.circle_stroke(pos2(left + 16.0, y - half), 3.0, stroke);
            painter.line_segment([pos2(left - 14.0, y - half - 9.0), pos2(left + 22.0, y - half - 2.0)], stroke);
            painter.line_segment([pos2(left, y - half), pos2(left, y + half)], outline);
        }
        w::WHISTLE => {
            // Fipple windway and labium window.
            painter.line_segment([pos2(left - 14.0, y - 2.0), pos2(left + 14.0, y - half)], stroke);
            painter.line_segment([pos2(left + 14.0, y - half - 2.0), pos2(left + 18.0, y - half + 2.0)], stroke);
            painter.line_segment([pos2(left, y - half), pos2(left, y + half)], outline);
        }
        w::TRUMPET | w::HORN => {
            // A cup the lips buzz against.
            painter.add(Shape::convex_polygon(vec![pos2(left, y - half), pos2(left - 14.0, y - half - 6.0), pos2(left - 14.0, y + half + 6.0), pos2(left, y + half)], color.gamma_multiply(0.5), stroke));
        }
        _ => {
            // A reed against the mouthpiece.
            painter.add(Shape::convex_polygon(vec![pos2(left, y - half), pos2(left - 18.0, y - 1.0), pos2(left - 18.0, y + 1.0), pos2(left, y + half)], color.gamma_multiply(0.5), stroke));
        }
    }
    let bars = egui::Rect::from_min_max(pos2(right + 40.0, rect.top() + 8.0), pos2(rect.right() - 10.0, rect.bottom() - 14.0));
    let count = 12;
    let width = bars.width() / count as f32;
    for n in 1..=count {
        let odd_only = kind == w::CLARINET && n % 2 == 0;
        let tall = if odd_only { 0.06 } else { (1.0 / (n as f32).powf(0.6)).min(1.0) };
        let x0 = bars.left() + (n - 1) as f32 * width;
        painter.rect_filled(egui::Rect::from_min_max(pos2(x0 + 1.0, bars.bottom() - tall * bars.height()), pos2(x0 + width - 1.0, bars.bottom())), 0.0, color.gamma_multiply(0.75));
    }
    let say = match kind {
        w::CLARINET => "odd harmonics below the tone-hole cutoff, woody bore formants",
        w::SAX => "every harmonic: wide conical brass bore with singing bell formants",
        w::DOUBLE_REED => "every harmonic: narrow cone with bright nasal double-reed formants",
        w::WHISTLE => "every harmonic: focused fipple flue with crisp onset chiff",
        w::TRUMPET => "every harmonic: flaring brass bell that blazes when blown hard",
        w::HORN => "every harmonic: deep wide bell with velvety warmth",
        _ => "every harmonic: open transverse pipe with airy edge-tone chiff",
    };
    painter.text(pos2(bars.left(), rect.bottom() - 2.0), Align2::LEFT_BOTTOM, say, FontId::proportional(9.0), theme::text_dim());
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    table.set_width(WIDTH);
    let color = theme::accent();
    let breath = theme::clip_loop();
    graph(table, track, device, breath);
    bore_picture(table, track, device, color);
    let kind = value(track, device, w::INSTRUMENT, session.transport.playhead).round() as usize;
    table.blocks(4, |row| {
        row.block(|table| {
            table.heading("Blown");
            table.line(|ui| choice(ui, track, device, w::INSTRUMENT, &w::INSTRUMENTS, color));
            table.row("Register", |ui| choice(ui, track, device, w::REGISTER, &w::REGISTERS, color));
            let embouchure = match kind {
                w::FLUTE | w::WHISTLE => "Jet",
                w::TRUMPET | w::HORN => "Lips",
                _ => "Reed",
            };
            knobs(table, track, device, session, color, &[(w::EMBOUCHURE, embouchure), (w::TONE, "Tone")]);
            if matches!(kind, w::TRUMPET | w::HORN) {
                table.row("Mute", |ui| choice(ui, track, device, w::MUTE, &w::MUTES, color));
            }
            let about = match kind {
                w::FLUTE => "Jet: how far the air travels to the edge; longer is brighter and breathier. Auto overblows to the second octave from D5",
                w::WHISTLE => "Jet: focuses the fipple windway for recorder, tin whistle and ocarina tones. Auto overblows cleanly at the octave",
                w::TRUMPET => "Lips: how tight, shaping their buzz into a bright flaring bell. Auto picks the bore's partial by the note",
                w::HORN => "Lips: how tight, into a deep velvety horn or tuba bell. Auto picks the bore's partial by the note",
                w::SAX => "Reed: how stiff; a softer one gives more subtone and warmth. Auto takes the octave key from F4",
                w::DOUBLE_REED => "Reed: how pinched, for oboe, english horn, bassoon and chanter. Auto takes the octave key from F4",
                _ => "Reed: how stiff; a softer one gives more and speaks sooner. Auto overblows to the twelfth above its break",
            };
            table.explain(about);
        });
        row.block(|table| {
            table.heading("Breath");
            knobs(table, track, device, session, breath, &[(w::BREATH, "Breath"), (w::NOISE, "Noise"), (w::ATTACK, "Attack"), (w::RELEASE, "Release"), (w::TONGUE, "Tongue"), (w::FLUTTER, "Flutter"), (w::GROWL, "Growl")]);
            table.explain("A note's pressure blows harder. Tongue pushes the breath at the onset, harder at higher velocity; Flutter is a flutter tongue, Growl a note sung into the bore");
        });
        let vibrato = theme::violet();
        row.block(|table| {
            table.heading("Vibrato");
            knobs(table, track, device, session, vibrato, &[(w::VIBRATO, "Depth"), (w::VIBRATO_RATE, "Rate")]);
            let about = match kind {
                w::FLUTE | w::WHISTLE => "A flute's vibrato is the breath, swelling the note; it comes in a third of a second after the onset",
                w::TRUMPET | w::HORN => "Brass vibrato is the lips, moving the pitch more than the level; it comes in a third of a second after the onset",
                _ => "Half breath, half pitch, as a reed player's; it comes in a third of a second after the onset",
            };
            table.explain(about);
        });
        let play = theme::text_dim();
        row.block(|table| {
            table.heading_with("Play", |ui| choice(ui, track, device, w::VOICES, &w::VOICE_MODES, play));
            knobs(table, track, device, session, play, &[(w::GLIDE, "Glide"), (w::TUNE, "Tune"), (w::VELOCITY, "Velocity"), (w::VOLUME, "Volume")]);
            table.explain("Mono and Legato play one note, a new one retuning the bore over the Glide while the breath goes on (Mono tongues it again); the note let go falls back to the key still held");
            mpe(table, track, device, session);
        });
    });
}
