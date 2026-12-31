//! The Kick Synth's editor: the hit drawn with its level and its pitch over it, each a line through points
//! to drag, bend, add and take away, over a time that has more room for its start; the click and the gate
//! beside it; then a row of cards for the partials, the drives, what velocity moves and the rumble.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::fx_editor::set;
use super::synth_editor::{choice, knob, load_row, toggle, value};
use super::theme;
use super::widgets::{self, Handle, Table};
use crate::audio::kick::preview;
use crate::audio_data::AudioBuffer;
use crate::media_cache::MediaCache;
use crate::model::kick::{self, BEND, Line, POINTS, TIME, VALUE};
use crate::model::{ClipKind, MediaRef, Track, Uid};
use crate::session::Session;

const RATE: f32 = 48000.0;
/// A knob's cell, less the line it shares with the next. The whole editor stands on ten of them, so that
/// its knobs and its blocks line up from top to bottom: seven under the hit and three beside it, and two
/// in each of the blocks below.
const KNOB: f32 = 93.0;
const WIDTH: f32 = KNOB * 10.0 + 1.0;
const GRAPH_W: f32 = KNOB * 7.0 + 1.0;
const GRAPH_H: f32 = 280.0;
/// The pitches at the graph's bottom and top, as their logarithms to 2.
const LOW: f64 = 4.321928;
const HIGH: f64 = 14.287712;

/// One of the two lines of the graph.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Which {
    Amp,
    Pitch,
}

/// What is taken hold of: a line's `k`th point, its start the first, or the bend of the way to it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Grip {
    Point(Which, usize),
    Bend(Which, usize),
}

impl Which {
    fn count(self) -> usize {
        if self == Which::Amp { kick::AMP_POINTS } else { kick::PITCH_POINTS }
    }

    /// The first parameter of its point `k`, counted from the first after its start.
    fn point(self, k: usize) -> usize {
        if self == Which::Amp { kick::amp(k) } else { kick::pitch(k) }
    }

    /// The parameters of its point `k`, its start the first, of `points` in all: when it is, where, and how
    /// the way to it bends, none for what can't be moved.
    fn sets(self, k: usize, points: usize) -> [Option<usize>; 3] {
        match (self, k) {
            (Which::Amp, 0) => [None, Some(kick::AMP_START), None],
            (Which::Pitch, 0) => [None, Some(kick::PITCH_START), None],
            (Which::Amp, k) if k + 1 == points => [None, None, Some(kick::AMP_CURVE)],
            (Which::Pitch, k) if k + 1 == points => [Some(kick::PITCH_TIME), Some(kick::PITCH), Some(kick::PITCH_CURVE)],
            (_, k) => [TIME, VALUE, BEND].map(|part| Some(self.point(k - 1) + part)),
        }
    }

    /// A value of the line's as its parameters have it, and how far up the graph that is.
    fn real(self, value: f64) -> f32 {
        (if self == Which::Amp { value * 100.0 } else { value.exp2() }) as f32
    }

    fn up(self, value: f64) -> f32 {
        (if self == Which::Amp { value } else { (value - LOW) / (HIGH - LOW) }).clamp(0.0, 1.0) as f32
    }

    fn value(self, up: f32) -> f64 {
        if self == Which::Amp { up as f64 } else { LOW + up as f64 * (HIGH - LOW) }
    }

    fn line(self, params: &[f32]) -> Line {
        let p = |i: usize| params.get(i).copied().unwrap_or_default() as f64;
        if self == Which::Amp { Line::amp(p) } else { Line::pitch(p) }
    }

    fn color(self) -> Color32 {
        if self == Which::Amp { theme::accent() } else { theme::clip_loop() }
    }
}

/// A line's points between its start and its end with one more at `x`, where the line is, or without the
/// `k`th; none where there can be no more.
fn with_point(line: &Line, x: f64) -> Option<Vec<[f64; 3]>> {
    let all = line.points();
    let mut inner = all[1..all.len() - 1].to_vec();
    if inner.len() >= POINTS || x >= all[all.len() - 1][0] {
        return None;
    }
    let at = inner.partition_point(|p| p[0] <= x);
    inner.insert(at, [x, line.at(x), 0.0]);
    Some(inner)
}

fn without_point(line: &Line, k: usize) -> Option<Vec<[f64; 3]>> {
    let all = line.points();
    (k > 0 && k + 1 < all.len()).then(|| {
        let mut inner = all[1..all.len() - 1].to_vec();
        inner.remove(k - 1);
        inner
    })
}

fn put(track: &mut Track, device: Uid, which: Which, points: &[[f64; 3]]) {
    for (k, [t, v, c]) in points.iter().enumerate() {
        for (part, real) in [(TIME, *t as f32 * 100.0), (VALUE, which.real(*v)), (BEND, *c as f32 * 100.0)] {
            set(track, device, which.point(k) + part, real);
        }
    }
    set(track, device, which.count(), points.len() as f32);
}

/// The parameters as they are at the playhead.
fn values(track: &Track, device: Uid, playhead: f64) -> Vec<f32> {
    let count = track.devices.iter().find(|d| d.id == device).map_or(0, |d| d.params.len());
    (0..count).map(|i| value(track, device, i, playhead)).collect()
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

fn graph(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, samples: &[Option<Arc<AudioBuffer>>]) {
    let playhead = session.transport.playhead;
    let (painter, response) = table.graph("Hit", GRAPH_H, Sense::click_and_drag());
    let (ui, rect) = (table.ui(), response.rect);
    // Under a line of its own for what is pointed at.
    let plot = egui::Rect::from_min_max(rect.min + vec2(10.0, 24.0), rect.max - vec2(10.0, 14.0));
    let params = values(track, device, playhead);
    let length = params.get(kick::LENGTH).copied().unwrap_or(500.0) as f64 / 1000.0;
    // Time as the lines have it, along a logarithm: straight between two points is straight here.
    let x = |share: f64| plot.left() + kick::along(share) as f32 * plot.width();
    let share_at = |px: f32| kick::share(((px - plot.left()) / plot.width()) as f64);
    let y = |up: f32| plot.bottom() - up * plot.height();
    for ms in [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0].into_iter().filter(|ms| *ms / 1000.0 < length * 0.96) {
        let gx = x(ms / 1000.0 / length);
        painter.line_segment([pos2(gx, plot.top()), pos2(gx, plot.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
        let label = if ms >= 1000.0 { format!("{}s", ms / 1000.0) } else { format!("{ms}ms") };
        painter.text(pos2(gx + 3.0, rect.bottom() - 7.0), Align2::LEFT_CENTER, label, FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
    }
    for (hz, label) in [(50.0f64, "50"), (100.0, "100"), (1000.0, "1k"), (10000.0, "10k")] {
        let gy = y(Which::Pitch.up(hz.log2()));
        painter.line_segment([pos2(plot.left(), gy), pos2(plot.right(), gy)], Stroke::new(1.0_f32, theme::clip_loop().gamma_multiply(0.15)));
        painter.text(pos2(plot.right() - 2.0, gy - 5.0), Align2::RIGHT_CENTER, label, FontId::proportional(9.0), theme::clip_loop().gamma_multiply(0.6));
    }
    painter.line_segment([pos2(plot.left(), plot.bottom()), pos2(plot.right(), plot.bottom())], Stroke::new(1.0_f32, theme::grid_beat()));

    let wave = cached_wave(ui, "kick_wave", device, &params, samples, length as f32);
    super::preview::paint_samples(&painter, plot, &wave, &|px| share_at(px) * length * RATE as f64, 0.0, track.color.gamma_multiply(0.55));

    let lines = [(Which::Amp, Which::Amp.line(&params)), (Which::Pitch, Which::Pitch.line(&params))];
    let steps = 260;
    for (which, line) in &lines {
        let drawn: Vec<Pos2> = (0..=steps)
            .map(|i| {
                let px = plot.left() + i as f32 / steps as f32 * plot.width();
                pos2(px, y(which.up(line.at(share_at(px)))))
            })
            .collect();
        if *which == Which::Amp {
            super::waveform::under(&painter, &drawn, plot.bottom(), which.color());
        }
        painter.add(Shape::line(drawn, Stroke::new(2.0_f32, which.color())));
    }
    let mut handles = Vec::new();
    for (which, line) in &lines {
        let (points, color) = (line.points(), which.color());
        for (k, p) in points.iter().enumerate() {
            let [_, value, bend] = which.sets(k, points.len());
            if value.is_some() {
                let name = if *which == Which::Amp { "Level" } else { "Pitch" };
                handles.push(Handle::new(Grip::Point(*which, k), name, pos2(x(p[0]), y(which.up(p[1]))), color));
            }
            // A way too short or flat to be bent has no handle for it.
            if bend.is_some() && k > 0 && (x(p[0]) - x(points[k - 1][0])) > 24.0 && (which.up(p[1]) - which.up(points[k - 1][1])).abs() > 0.02 {
                let middle = kick::share((kick::along(points[k - 1][0]) + kick::along(p[0])) * 0.5);
                let name = if *which == Which::Amp { "Level's bend" } else { "Pitch's bend" };
                handles.push(Handle::new(Grip::Bend(*which, k), name, pos2(x(middle), y(which.up(line.at(middle)))), color).bends());
            }
        }
    }
    let held = widgets::handles(&painter, &response, &handles);
    let line_of = |which: Which| if which == Which::Amp { &lines[0].1 } else { &lines[1].1 };
    if let Some((grip, pos)) = held.dragged() {
        let up = ((plot.bottom() - pos.y) / plot.height()).clamp(0.0, 1.0);
        match grip {
            Grip::Point(which, k) => {
                let points = line_of(which).points();
                let [time, value, _] = which.sets(k, points.len());
                if let Some(time) = time {
                    let before = points[k - 1][0];
                    let after = points.get(k + 1).map_or(1.0, |p| p[0]);
                    set(track, device, time, share_at(pos.x).clamp(before, after) as f32 * 100.0);
                }
                if let Some(value) = value {
                    set(track, device, value, which.real(which.value(up)));
                }
            }
            Grip::Bend(which, k) => {
                let line = line_of(which);
                if let Some(bend) = which.sets(k, line.points().len())[2] {
                    set(track, device, bend, line.bend_through(k, which.value(up)) as f32 * 100.0);
                }
            }
        }
    } else if response.double_clicked()
        && let Some(at) = response.interact_pointer_pos()
    {
        let changed = match held.on.map(|h| h.sets) {
            Some(Grip::Point(which, k)) => without_point(line_of(which), k).map(|p| (which, p)),
            Some(Grip::Bend(which, k)) => {
                if let Some(bend) = which.sets(k, line_of(which).points().len())[2] {
                    set(track, device, bend, 0.0);
                }
                None
            }
            None => {
                let far = |which: Which| (y(which.up(line_of(which).at(share_at(at.x)))) - at.y).abs();
                let which = if far(Which::Amp) <= far(Which::Pitch) { Which::Amp } else { Which::Pitch };
                with_point(line_of(which), share_at(at.x)).map(|p| (which, p))
            }
        };
        if let Some((which, points)) = changed {
            put(track, device, which, &points);
            session.action_label = Some("Edit Kick Points".into());
        }
    }
    let mut right = rect.right_top() + vec2(-10.0, 8.0);
    for (label, which) in [("PITCH", Which::Pitch), ("LEVEL", Which::Amp)] {
        let w = painter.text(right, Align2::RIGHT_TOP, label, FontId::proportional(10.0), which.color()).width();
        right.x -= w + 8.0;
    }
    let tip = match held.on.map(|h| (h.name, h.sets)) {
        Some((name, Grip::Point(which, k))) => {
            let [t, v, _] = line_of(which).points()[k];
            let unit = if which == Which::Amp { "%" } else { "Hz" };
            format!("{name}: {:.0} {unit} at {:.1} ms", which.real(v), t * length * 1000.0)
        }
        Some((name, Grip::Bend(which, k))) => format!("{name}: {:.0} %", line_of(which).points()[k][2] * 100.0),
        None => "Drag the points and the rings between them; double-click to add a point or take one away".to_string(),
    };
    painter.text(rect.left_top() + vec2(10.0, 8.0), Align2::LEFT_TOP, tip, FontId::proportional(10.0), theme::text_dim());
}

fn click_preview(table: &mut Table<'_>, track: &Track, device: Uid, samples: &[Option<Arc<AudioBuffer>>]) {
    let (painter, graph) = table.graph("Click", 56.0, Sense::hover());
    let rect = graph.rect;
    let mut params = values(track, device, 0.0);
    if params.len() > kick::OUTPUT {
        for (i, v) in [(kick::SUB_LEVEL, 0.0), (kick::CLICK_LEVEL, 100.0), (kick::DRIVE_MIX, 0.0), (kick::RUMBLE_LEVEL, 0.0), (kick::LIMIT, 0.0)] {
            params[i] = v;
        }
    }
    let span = if params.get(kick::CLICK_TYPE).is_some_and(|v| v.round() as usize == kick::SAMPLE_CLICK) { 0.25 } else { 0.05 };
    let wave = cached_wave(table.ui(), "kick_click", device, &params, samples, span);
    let peak = (0..wave.len()).fold(1e-6f32, |m, i| m.max(wave.sample(i).abs()));
    let normalized: Vec<f32> = (0..wave.len()).map(|i| wave.sample(i) / peak).collect();
    let wave = AudioBuffer::new(wave.rate, normalized.clone(), normalized);
    let plot = rect.shrink2(vec2(4.0, 2.0));
    let per_px = wave.len() as f64 / plot.width() as f64;
    super::preview::paint_samples(&painter, plot, &wave, &|x| (x - plot.left()) as f64 * per_px, 0.0, theme::arm());
}

/// The click types as buttons. Sample plays the loaded sample, asking for one if none is loaded yet.
fn click_choice(ui: &mut Ui, track: &mut Track, device: Uid, loaded: bool, session: &mut Session) {
    let current = value(track, device, kick::CLICK_TYPE, session.transport.playhead).round() as usize;
    match widgets::choices(ui, &kick::CLICKS, current, theme::arm()) {
        Some(kick::SAMPLE_CLICK) if !loaded => {
            if let Some(path) = super::media::pick(ClipKind::Audio, LOAD) {
                load_click(track, device, path);
                session.action_label = Some("Load Click Sample".into());
            }
        }
        Some(i) => set(track, device, kick::CLICK_TYPE, i as f32),
        None => {}
    }
}

/// What the dialog for a click's sample asks.
const LOAD: &str = "Load click sample";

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

/// Knobs in the colours of what they move in the graph.
fn knobs(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, list: &[(usize, &str, Color32)]) {
    table.grid(list.len(), |ui, k| knob(ui, track, device, list[k].0, list[k].1, list[k].2, session));
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, media: &mut MediaCache) {
    table.set_width(WIDTH);
    let click = track.devices.iter().find(|d| d.id == device).and_then(|d| d.samples.first().cloned().flatten());
    let samples = vec![click.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| media.audio(p))];
    let playhead = session.transport.playhead;
    let (amp, pitch, tone, fx, rumble, play) = (theme::accent(), theme::clip_loop(), theme::solo(), theme::violet(), theme::clip_loop(), theme::text_dim());
    table.blocks(2, |row| {
        row.block_of(GRAPH_W, |table| {
            table.title("Hit", "the body's level and its pitch, through points over its length");
            graph(table, track, device, session, &samples);
            knobs(table, track, device, session, &[(kick::LENGTH, "Length", amp), (kick::SUB_LEVEL, "Level", amp), (kick::PITCH_START, "From", pitch), (kick::PITCH, "Pitch", pitch), (kick::PITCH_TIME, "Settles", pitch), (kick::HARMONICS, "Partials", tone), (kick::OUTPUT, "Output", play)]);
        });
        row.block(|table| {
            let mut loaded = None;
            let part = table.part(|table| {
                table.heading("Click");
                table.line(|ui| click_choice(ui, track, device, click.is_some(), session));
                click_preview(table, track, device, &samples);
                let kind = value(track, device, kick::CLICK_TYPE, playhead).round() as usize;
                if kind == kick::SAMPLE_CLICK {
                    loaded = load_row(table, LOAD, "An audio file for the click, or drop one here", click.as_ref());
                }
                let click = theme::arm();
                if kind == kick::SAMPLE_CLICK {
                    knobs(table, track, device, session, &[(kick::CLICK_LEVEL, "Level", click), (kick::CLICK_DECAY, "Decay", click), (kick::CLICK_TONE, "Tone", click)]);
                } else {
                    knobs(table, track, device, session, &[(kick::CLICK_LEVEL, "Level", click), (kick::CLICK_ATTACK, "Attack", click), (kick::CLICK_DECAY, "Decay", click), (kick::CLICK_TONE, "Tone", click), (kick::CLICK_FOCUS, "Focus", click), (kick::WIDTH, "Width", play), (kick::CLICK_KNOCK, "Knock", tone), (kick::KNOCK_PITCH, "Knock pitch", tone), (kick::KNOCK_DECAY, "Knock decay", tone), (kick::CLICK_TAIL, "Tail", rumble), (kick::TAIL_DECAY, "Tail decay", rumble), (kick::VARIATION, "Variation", play)]);
                }
            });
            if let Some(path) = loaded.or(widgets::file_drop(&part.response, theme::arm())) {
                load_click(track, device, path);
                session.action_label = Some("Load Click Sample".into());
            }
        });
    });
    let columns = |n: f32| KNOB * n + 1.0;
    table.blocks(4, |row| {
        row.block_of(columns(3.0), |table| {
            table.heading("Partials");
            for k in 0..kick::PARTIALS {
                let names = [["2 Level", "2 Ratio", "2 Decay"], ["3 Level", "3 Ratio", "3 Decay"], ["4 Level", "4 Ratio", "4 Decay"]][k];
                let of: Vec<(usize, &str, Color32)> = [kick::LEVEL, kick::RATIO, kick::DECAY].into_iter().zip(names).map(|(part, name)| (kick::partial(k) + part, name, tone)).collect();
                knobs(table, track, device, session, &of);
            }
            table.explain("Waves over the body at a ratio of its pitch, as loud as Partials over the graph has them, each dying away sooner the higher its Decay: a beater's knock, or a body that is heard on small speakers");
        });
        row.block_of(columns(2.0), |table| {
            table.part(|table| {
                table.heading("Body's drive");
                table.line(|ui| choice(ui, track, device, kick::SUB_DRIVE_TYPE, &kick::DRIVES, fx));
                knobs(table, track, device, session, &[(kick::SUB_DRIVE, "Drive", fx), (kick::SUB_MIX, "Mix", fx)]);
                table.explain("Before the click is on it, so that it stays clean");
            });
            table.part(|table| {
                table.heading_with("Gate", |ui| choice(ui, track, device, kick::GATE, &["Off", "On"], amp));
                knobs(table, track, device, session, &[(kick::RELEASE, "Release", amp), (kick::GLIDE, "Glide", play)]);
                table.row("Key track", |ui| {
                    toggle(ui, track, device, kick::KEY_TRACK, "K", pitch);
                    widgets::caption_cell(ui, "from C1");
                });
                table.explain("Gated, a hit ends Release after its note, so a note's length cuts a long kick. Key-tracked, a note over one that isn't over yet slides into it over the Glide");
            });
        });
        row.block_of(columns(2.0), |table| {
            table.heading("Drive");
            table.line(|ui| choice(ui, track, device, kick::DRIVE_TYPE, &kick::DRIVES, fx));
            knobs(table, track, device, session, &[(kick::DRIVE, "Drive", fx), (kick::DRIVE_MIX, "Mix", fx), (kick::TONE, "Tone", fx), (kick::LOW_CUT, "Low Cut", fx), (kick::LIMIT, "Limit", fx)]);
            table.explain("On the body and the click. Low Cut takes out what the system can't play; Limit brings the hit up against its ceiling");
        });
        row.block(|table| {
            table.part(|table| {
                table.heading("Velocity to");
                knobs(table, track, device, session, &[(kick::VELOCITY, "Level", play), (kick::VEL_PITCH, "Pitch", pitch), (kick::VEL_CLICK, "Click", theme::arm()), (kick::VEL_DRIVE, "Drive", fx), (kick::VEL_DECAY, "Length", amp)]);
                table.explain("What a soft hit loses: its level, how far its pitch falls, its click, its drives and its length");
            });
            table.part(|table| {
                table.heading("Rumble");
                knobs(table, track, device, session, &[(kick::RUMBLE_LEVEL, "Level", rumble), (kick::RUMBLE_DECAY, "Decay", rumble), (kick::RUMBLE_TONE, "Tone", rumble)]);
                table.explain("A dark tail that comes up as the hit dies away, fed back and rounded off. The click's Width spreads it too; the low end stays in the middle");
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_added_leaves_the_line_and_taken_away_leaves_the_rest() {
        let line = Line::new(&[[0.0, 1.0, 0.0], [0.2, 0.6, 0.0], [1.0, 0.0, 0.0]]);
        let more = with_point(&line, 0.5).unwrap();
        assert_eq!(more.iter().map(|p| p[0]).collect::<Vec<_>>(), [0.2, 0.5]);
        let whole = Line::new(&[&[[0.0, 1.0, 0.0]], &more[..], &[[1.0, 0.0, 0.0]]].concat());
        for x in [0.05, 0.3, 0.5, 0.7, 0.9] {
            assert!((whole.at(x) - line.at(x)).abs() < 1e-9, "at {x}");
        }
        assert_eq!(without_point(&whole, 2).unwrap(), vec![[0.2, 0.6, 0.0]]);
        assert!(without_point(&whole, 0).is_none() && without_point(&whole, 3).is_none(), "its ends stay");
        let full = Line::new(&(0..POINTS + 2).map(|k| [k as f64 / 7.0, 0.5, 0.0]).collect::<Vec<_>>());
        assert!(with_point(&full, 0.5).is_none());
    }

    #[test]
    fn each_point_of_the_graph_sets_its_own_parameters() {
        let mut track = Track::new(Uid(1), "Kick", Color32::RED);
        track.devices.push(crate::model::Device::create("Kick Synth", Uid(2)).unwrap());
        put(&mut track, Uid(2), Which::Pitch, &[[0.01, 400f64.log2(), 0.5], [0.1, 90f64.log2(), -0.25]]);
        let line = Which::Pitch.line(&values(&track, Uid(2), 0.0));
        assert_eq!(line.points().len(), 4);
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
        assert!(near(line.points()[1], [0.01, 400f64.log2(), 0.5]) && near(line.points()[2], [0.1, 90f64.log2(), -0.25]), "{:?}", line.points());
        assert_eq!(Which::Pitch.sets(3, 4), [Some(kick::PITCH_TIME), Some(kick::PITCH), Some(kick::PITCH_CURVE)]);
        assert_eq!(Which::Amp.sets(0, 4), [None, Some(kick::AMP_START), None]);
    }
}
