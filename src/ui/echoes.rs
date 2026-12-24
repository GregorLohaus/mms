//! The picture of echoes after what they are of, over time, for the devices that make them: the
//! Delay and the Pitch Shifter, of the sound, and the Note Echo, of its notes.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Response, Sense, Stroke, pos2, vec2};

use super::synth_editor::value;
use super::theme;
use super::widgets::{Handle, Table, handles};
use crate::model::division::Timing;
use crate::model::{ParamTarget, Track, Uid};
use crate::session::Session;

/// How tall it is where it has the width to itself.
pub(super) const HEIGHT: f32 = 120.0;
/// From the graph's sides to the first and last moment, and from its bottom and top to nothing and
/// all of a level.
const SIDE: f32 = 12.0;
const BOTTOM: f32 = 16.0;
const LEVELS: f32 = 28.0;

/// The graph they are drawn on.
pub(super) struct Graph {
    pub painter: egui::Painter,
    pub response: Response,
    pub rect: Rect,
    /// How many milliseconds it shows.
    pub span: f32,
}

impl Graph {
    /// A graph `span` milliseconds wide, unless one of its handles is dragged: then it holds still, as
    /// it goes by the time that is being changed.
    pub fn new(table: &mut Table<'_>, device: Uid, height: f32, span: f32) -> Self {
        let (painter, response) = table.graph("Echoes", height, Sense::drag());
        let key = egui::Id::new(("echoes_span", device));
        let span = if response.dragged() { table.ui().data(|d| d.get_temp::<f32>(key)).unwrap_or(span) } else { span };
        table.ui().data_mut(|d| d.insert_temp(key, span));
        let graph = Self { painter, rect: response.rect, response, span };
        graph.times(&graph.painter, graph.rect);
        graph
    }

    /// Lines at round times down `rect`, in another graph under it too, named at its bottom.
    pub fn times(&self, painter: &egui::Painter, rect: Rect) {
        let mut labelled = f32::NEG_INFINITY;
        for ms in [50.0, 100.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0, 32000.0].into_iter().filter(|ms| *ms < self.span && *ms > self.span / 60.0) {
            let x = self.x(ms);
            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom() - 12.0)], Stroke::new(1.0_f32, theme::grid_sub()));
            // Only where there is room beside the last label.
            if x - labelled > 44.0 {
                let text = if ms >= 1000.0 { format!("{}s", ms / 1000.0) } else { format!("{ms}ms") };
                painter.text(pos2(x + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, text, FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
                labelled = x;
            }
        }
    }

    pub fn x(&self, ms: f32) -> f32 {
        self.rect.left() + SIDE + ms / self.span * (self.rect.width() - 2.0 * SIDE)
    }

    pub fn ms(&self, x: f32) -> f32 {
        (x - self.rect.left() - SIDE) / (self.rect.width() - 2.0 * SIDE) * self.span
    }

    pub fn y(&self, level: f32) -> f32 {
        self.rect.bottom() - BOTTOM - level.clamp(0.0, 1.0) * (self.rect.height() - LEVELS)
    }

    pub fn level(&self, y: f32) -> f32 {
        (self.rect.bottom() - BOTTOM - y) / (self.rect.height() - LEVELS)
    }

    /// One as loud as `level` at `ms`.
    pub fn stem(&self, ms: f32, level: f32, color: Color32) {
        let x = self.x(ms);
        self.painter.line_segment([pos2(x, self.y(0.0)), pos2(x, self.y(level))], Stroke::new(4.0_f32, color));
    }

    /// The same going on for `long`, with its name, if it has one, under its top or, where that is too
    /// low, over it.
    pub fn held(&self, ms: f32, long: f32, level: f32, name: Option<String>, color: Color32) {
        self.stem(ms, level, color);
        let y = self.y(level);
        self.painter.line_segment([pos2(self.x(ms), y), pos2(self.x(ms + long), y)], Stroke::new(1.5_f32, color));
        if let Some(name) = name {
            let (off, align) = if y + 14.0 < self.y(0.0) { (3.0, Align2::LEFT_TOP) } else { (-2.0, Align2::LEFT_BOTTOM) };
            self.painter.text(pos2(self.x(ms) + 7.0, y + off), align, name, FontId::proportional(9.0), theme::text_dim());
        }
    }

    /// What they are, in the corner.
    pub fn caption(&self, text: String) {
        self.painter.text(self.rect.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, text, FontId::monospace(10.0), theme::text_dim());
    }
}

/// Echoes of a sound as `echoes` draws them: the parameters that set them, and where they are now, in
/// ms and as shares of full.
pub(super) struct Echoes<'a> {
    /// What dragging one is called in the history.
    pub label: &'a str,
    pub timing: Timing,
    pub feedback: usize,
    /// How late the first is, and each after the last.
    pub first: f32,
    pub every: f32,
    pub level: f32,
    pub mix: f32,
}

/// The dry sound and its echoes over time, each as tall as it is loud, in the colour and with the name
/// `mark` gives the `k`th: the first to drag for the time, the second for the feedback.
#[allow(clippy::too_many_arguments)]
pub(super) fn echoes(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, tempo: f64, height: f32, shape: &Echoes<'_>, mark: impl Fn(usize) -> (Color32, Option<String>)) {
    let &Echoes { label, timing, feedback, first, every, level: again, mix } = shape;
    let playhead = session.transport.playhead;
    let graph = Graph::new(table, device, height, (every * 8.0).clamp(500.0, 8000.0).max((first + every) * 1.1));
    graph.stem(0.0, 1.0 - mix, theme::text_dim());
    let at = |k: usize| first + every * (k - 1) as f32;
    let mut level = mix;
    let mut k = 1;
    let mut named = f32::NEG_INFINITY;
    while graph.x(at(k)) < graph.rect.right() && level > 0.005 && k < 64 {
        let x = graph.x(at(k));
        let (shade, name) = mark(k);
        graph.stem(at(k), level, shade.gamma_multiply(0.4 + 0.6 * level / mix.max(1e-3)));
        if let Some(name) = name.filter(|name| x - named > 6.0 * name.chars().count() as f32) {
            // Clear of the handles on the first two.
            let above = if k <= 2 { 9.0 } else { 3.0 };
            graph.painter.text(pos2(x, graph.y(level) - above), Align2::CENTER_BOTTOM, name, FontId::proportional(9.0), shade);
            named = x;
        }
        level *= again;
        k += 1;
    }
    let ends = [Handle::new(timing.time, "Time", pos2(graph.x(first), graph.y(mix)), mark(1).0), Handle::new(feedback, "Feedback", pos2(graph.x(at(2)), graph.y(mix * again)), theme::accent())];
    // With none mixed in there is no second one to set the feedback by.
    let held = handles(&graph.painter, &graph.response, if mix > 0.0 { &ends } else { &ends[..1] });
    if let Some((index, pos)) = held.dragged() {
        if index == timing.time {
            set_time(track, device, timing, value(track, device, timing.sync, playhead) >= 0.5, graph.ms(pos.x), tempo);
        } else if let Some(p) = track.param_mut(ParamTarget::Device { device, param: index }) {
            p.value = p.normalize((graph.level(pos.y) / mix * 100.0).clamp(0.0, 100.0));
        }
        session.action_label = Some(label.into());
    }
    graph.caption(format!("{} · {:.0}% feedback", time_text(track, device, timing, playhead, first), again * 100.0));
}

/// Sets the time of a device's echoes to `ms`, or with Sync on to the note value nearest to it,
/// straight, dotted or a triplet.
pub(super) fn set_time(track: &mut Track, device: Uid, timing: Timing, synced: bool, ms: f32, tempo: f64) {
    let mut set = |index: usize, real: f32| {
        if let Some(p) = track.param_mut(ParamTarget::Device { device, param: index }) {
            p.value = p.normalize(real);
        }
    };
    if !synced {
        // Held to its own range.
        set(timing.time, ms);
        return;
    }
    let beats = crate::model::seconds_to_beats(ms.max(1.0) as f64 / 1000.0, tempo);
    let nearest = crate::model::division::notes(1, 32)
        .iter()
        .enumerate()
        .flat_map(|(i, v)| crate::model::division::Feel::ALL.iter().enumerate().map(move |(f, feel)| (i, f, v.beats * feel.factor())))
        .min_by(|a, b| (a.2 / beats).ln().abs().total_cmp(&(b.2 / beats).ln().abs()));
    if let Some((i, f, _)) = nearest {
        set(timing.division, i as f32);
        set(timing.feel, f as f32);
    }
}

/// The time of a device's echoes, `ms`, in words: with Sync on its note value too.
pub(super) fn time_text(track: &Track, device: Uid, timing: Timing, playhead: f64, ms: f32) -> String {
    let label = |i: usize| track.param(ParamTarget::Device { device, param: i }).map_or(String::new(), |p| p.labels.get(value(track, device, i, playhead).round().max(0.0) as usize).cloned().unwrap_or_default());
    if value(track, device, timing.sync, playhead) < 0.5 {
        return format!("{ms:.0} ms");
    }
    let feel = label(timing.feel);
    let feel = if feel == "Straight" { String::new() } else { format!(" {}", feel.to_lowercase()) };
    format!("{}{feel} · {ms:.0} ms", label(timing.division))
}
