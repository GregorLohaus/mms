use eframe::egui::{self, Align2, Color32, FontId, Painter, Rect, Response, Sense, Stroke, Ui, pos2, vec2};

use super::devices::{duck_graph, sidechain_picker};
use super::synth_editor::knobs;
use super::theme;
use super::widgets::{self, Table};
use crate::audio::Probe;
use crate::model::{Track, Uid, duck};
use crate::session::Session;

const WIDTH: f32 = 720.0;
const SCOPE_H: f32 = 190.0;

fn db(level: f32) -> f32 {
    if level <= 1e-6 {
        return 0.0;
    }
    ((20.0 * level.log10() + 48.0) / 48.0).clamp(0.0, 1.0)
}

/// The scope's own clock. Probes arrive in audio-callback bursts, so the picture scrolls on a steady
/// estimate of the probe rate that trails the newest probe slightly.
#[derive(Clone, Copy, Default)]
pub(super) struct Clock {
    position: f64,
    rate: f64,
    anchor: (u64, f64),
    time: f64,
}

impl Clock {
    pub(super) fn advance(&mut self, seen: u64, now: f64, playing: bool) -> f64 {
        let newest = seen as f64;
        if self.time == 0.0 || self.position > newest || newest - self.position > crate::audio::PROBE_HISTORY as f64 {
            *self = Self { position: newest, anchor: (seen, now), time: now, rate: self.rate };
        }
        if seen != self.anchor.0 {
            let dt = now - self.anchor.1;
            if dt > 1e-3 && dt < 0.5 {
                let rate = (seen - self.anchor.0) as f64 / dt;
                self.rate = if self.rate == 0.0 { rate } else { self.rate * 0.9 + rate * 0.1 };
            }
            self.anchor = (seen, now);
        }
        let dt = (now - self.time).clamp(0.0, 0.1);
        self.time = now;
        if playing && self.rate > 0.0 {
            self.position += self.rate * dt;
            let target = newest - self.rate * 0.03;
            self.position += (target - self.position) * 0.1;
        } else {
            self.position = newest;
        }
        self.position = self.position.min(newest);
        self.position
    }
}

/// What a device's probes said over the last while, in columns across a plot that scroll by as it plays.
struct Columns {
    /// Each the furthest its probes went, none where there weren't any.
    probes: Vec<Option<Probe>>,
    /// Where `waveform::paint` puts them.
    rect: Rect,
    /// Where the first one's middle is, and how far apart they are.
    first: f32,
    apart: f32,
}

impl Columns {
    /// Those of `device` across `plot`, under `id`; none before it has said anything.
    fn of(ui: &Ui, painter: &Painter, plot: Rect, device: Uid, session: &Session, id: egui::Id) -> Option<Self> {
        let history = session.probes.get(&device).filter(|h| !h.is_empty())?;
        let (seen, playing) = (session.probes_seen.get(&device).copied().unwrap_or(0), session.hearing(device));
        let mut clock: Clock = ui.data(|d| d.get_temp(id)).unwrap_or_default();
        let position = clock.advance(seen, ui.input(|i| i.time), playing);
        ui.data_mut(|d| d.insert_temp(id, clock));
        if playing {
            ui.ctx().request_repaint();
        }
        // Columns hold a fixed number of probes counted from the very first one, so a column's contents
        // never change as the picture scrolls; only the newest column fills up.
        let px = 1.0 / ui.ctx().pixels_per_point();
        let columns = super::waveform::columns_for(painter, plot);
        let per = (crate::audio::PROBE_HISTORY / columns).max(1) as u64;
        let oldest = seen.saturating_sub(history.len() as u64);
        let end = position / per as f64;
        let shift = end.fract() as f32 * px;
        let last = end.floor() as i64;
        let mut probes: Vec<Option<Probe>> = Vec::with_capacity(columns + 1);
        for c in 0..=columns as i64 {
            let b = last - columns as i64 + c;
            let (a, z) = ((b.max(0) as u64 * per).max(oldest), ((b + 1).max(0) as u64 * per).min(seen).min(position.ceil() as u64));
            if b < 0 || z <= a {
                probes.push(None);
                continue;
            }
            let mut p = Probe { gain: 1.0, level: f32::NEG_INFINITY, ..Default::default() };
            for s in history.range((a - oldest) as usize..(z - oldest) as usize) {
                p.key = p.key.max(s.key);
                p.input = p.input.max(s.input);
                p.output = p.output.max(s.output);
                p.gain = p.gain.min(s.gain);
                p.level = p.level.max(s.level);
            }
            probes.push(Some(p));
        }
        let left = plot.left() - shift;
        Some(Self { probes, rect: Rect::from_min_max(pos2(left, plot.top()), pos2(left + (columns + 1) as f32 * px, plot.bottom())), first: left + 0.5 * px, apart: px })
    }

    /// A bar for each from and to where `f` says, as `waveform::paint` takes them.
    fn bars(&self, f: impl Fn(&Probe) -> [f32; 2]) -> Vec<[f32; 2]> {
        self.probes.iter().map(|b| b.as_ref().map_or(super::waveform::GAP, &f)).collect()
    }

    /// A line through each at the height `y` gives it.
    fn line(&self, y: impl Fn(&Probe) -> f32, stroke: Stroke) -> egui::Shape {
        egui::Shape::line(self.probes.iter().enumerate().filter_map(|(c, b)| b.as_ref().map(|p| pos2(self.first + c as f32 * self.apart, y(p)))).collect(), stroke)
    }
}

/// A graph of the level a device goes by (its probes' `level`).
pub(super) struct Detector {
    pub painter: Painter,
    pub response: Response,
    /// Where the level is drawn: right of its scale, and under a line for what the caller has to say.
    pub plot: Rect,
    /// The level at its foot and at its top, in dB.
    range: [f32; 2],
}

impl Detector {
    pub fn y(&self, db: f32) -> f32 {
        self.plot.bottom() - ((db - self.range[0]) / (self.range[1] - self.range[0])).clamp(0.0, 1.0) * self.plot.height()
    }

    pub fn db(&self, y: f32) -> f32 {
        self.range[0] + ((self.plot.bottom() - y) / self.plot.height()).clamp(0.0, 1.0) * (self.range[1] - self.range[0])
    }
}

/// The level a device goes by across `table`, scrolling by as it plays, lit in `color` where it is over
/// the `threshold`, whose line the caller may put a handle on.
pub(super) fn detector(table: &mut Table<'_>, device: Uid, session: &Session, height: f32, range: [f32; 2], threshold: f32, color: Color32) -> Detector {
    let (painter, response) = table.graph("Detector", height, Sense::drag());
    let ui = table.ui();
    let plot = Rect::from_min_max(response.rect.min + vec2(26.0, 20.0), response.rect.max);
    let graph = Detector { painter, response, plot, range };
    for db in (range[0] as i32..range[1] as i32).filter(|db| db % 12 == 0 && *db as f32 > range[0]) {
        let y = graph.y(db as f32);
        graph.painter.line_segment([pos2(plot.left(), y), pos2(plot.right(), y)], Stroke::new(1.0_f32, theme::grid_sub()));
        graph.painter.text(pos2(plot.left() - 4.0, y), Align2::RIGHT_CENTER, format!("{db}"), FontId::proportional(9.0), theme::text_dim());
    }
    match Columns::of(ui, &graph.painter, plot, device, session, ui.id().with(("detector", device))) {
        Some(columns) => {
            // From -1 at the foot to 1 at the top.
            let to = |db: f32| 2.0 * ((db - range[0]) / (range[1] - range[0])).clamp(0.0, 1.0) - 1.0;
            let clipped = graph.painter.with_clip_rect(plot);
            super::waveform::paint(&clipped, columns.rect, columns.bars(|p| [-1.0, to(p.level.min(threshold))]), theme::text_dim().gamma_multiply(0.6));
            super::waveform::paint(&clipped, columns.rect, columns.bars(|p| if p.level > threshold { [to(threshold), to(p.level)] } else { super::waveform::GAP }), color.gamma_multiply(0.9));
        }
        None => widgets::placeholder(&graph.painter, plot, "Play the song to see what it goes by"),
    }
    let y = graph.y(threshold);
    graph.painter.line_segment([pos2(plot.left(), y), pos2(plot.right(), y)], Stroke::new(1.5_f32, color));
    graph
}

/// A device's input and output across `table`, scrolling by as it plays, optionally with the
/// sidechain below and the gain it applied drawn on top. Effect editors share it.
pub(super) fn scope(table: &mut Table<'_>, device: Uid, session: &Session, height: f32, sidechain: bool, gain_line: bool) {
    let (painter, graph) = table.graph("Levels", height, Sense::hover());
    let (ui, rect) = (table.ui(), graph.rect);
    let inner = rect.shrink2(vec2(8.0, 8.0));
    let lane = if sidechain { Rect::from_min_max(pos2(inner.left(), inner.bottom() - 34.0), inner.max) } else { Rect::from_min_max(pos2(inner.left(), inner.bottom()), inner.max) };
    let plot = Rect::from_min_max(inner.min, pos2(inner.right(), if sidechain { lane.top() - 8.0 } else { inner.bottom() }));
    let mid = plot.center().y;
    painter.line_segment([pos2(plot.left(), mid), pos2(plot.right(), mid)], Stroke::new(1.0_f32, theme::grid_sub()));
    if sidechain {
        painter.line_segment([pos2(lane.left(), lane.top() - 4.0), pos2(lane.right(), lane.top() - 4.0)], Stroke::new(1.0_f32, theme::separator()));
    }
    let id = ui.id().with(("duck_scope", device));
    let Some(columns) = Columns::of(ui, &painter, plot, device, session, id) else {
        let hint = if sidechain { "Play the song or a note to see the sidechain and the ducked result" } else { "Play the song or a note to see what comes in and goes out" };
        widgets::placeholder(&painter, plot, hint);
        return;
    };
    // The scale rises at once to the loudest in sight and falls slowly.
    let frame_peak = columns.probes.iter().flatten().fold(1e-4f32, |m, p| m.max(p.input).max(p.output));
    let scale = ui.data(|d| d.get_temp::<f32>(id.with("scale"))).unwrap_or(0.0);
    let scale = frame_peak.max(scale * (1.0 - (ui.input(|i| i.stable_dt) * 0.7).min(1.0)));
    ui.data_mut(|d| d.insert_temp(id.with("scale"), scale));
    let lin = |v: f32| (v / scale).clamp(0.0, 1.0) * 0.96;
    let clipped = painter.with_clip_rect(plot);
    super::waveform::paint(&clipped, columns.rect, columns.bars(|p| [-lin(p.input), lin(p.input)]), theme::text_dim().gamma_multiply(0.7));
    super::waveform::paint(&clipped, columns.rect, columns.bars(|p| [-lin(p.output), lin(p.output)]), theme::solo().gamma_multiply(0.9));
    if sidechain {
        let whole = Rect::from_x_y_ranges(columns.rect.x_range(), lane.y_range());
        super::waveform::paint(&painter.with_clip_rect(lane), whole, columns.bars(|p| [-1.0, -1.0 + 2.0 * db(p.key)]), theme::arm().gamma_multiply(0.8));
    }
    if gain_line {
        clipped.add(columns.line(|p| plot.top() + (1.0 - p.gain) * plot.height(), Stroke::new(1.6_f32, theme::text())));
    }
    painter.line_segment([pos2(inner.right(), inner.top()), pos2(inner.right(), inner.bottom())], Stroke::new(1.0_f32, theme::playhead().gamma_multiply(0.5)));
    if gain_line {
        let latest = session.probes.get(&device).and_then(|h| h.back().copied()).unwrap_or_default();
        let reduction = 20.0 * latest.gain.max(1e-4).log10();
        painter.text(
            rect.right_top() + vec2(-10.0, 8.0),
            Align2::RIGHT_TOP,
            if reduction > -0.05 { "0.0 dB".to_string() } else { format!("{reduction:.1} dB") },
            FontId::monospace(11.0),
            if latest.gain < 0.98 { theme::text() } else { theme::text_dim() },
        );
    }
    if sidechain {
        painter.text(lane.left_top() + vec2(2.0, -2.0), Align2::LEFT_TOP, "SIDECHAIN", FontId::proportional(9.0), theme::arm().gamma_multiply(0.8));
    }
}

/// What the colours in the scope are, from the last to the first: at the end of its row.
fn legend(ui: &mut Ui) {
    for (color, label) in [(theme::text(), "Gain"), (theme::solo(), "Output"), (theme::text_dim(), "Input"), (theme::arm(), "Sidechain")] {
        widgets::caption_cell_of(ui, color, label);
    }
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, sources: &[(crate::model::Sidechain, String)]) {
    table.set_width(WIDTH);
    let color = theme::solo();
    table.heading_with("Sidechain", |ui| {
        widgets::at_end(ui, legend);
        if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
            sidechain_picker(ui, d, sources);
        }
    });
    scope(table, device, session, SCOPE_H, true, true);
    let live = session.probes.get(&device).and_then(|h| h.back().copied()).filter(|_| session.hearing(device));
    duck_graph(table, track, device, color, live, 92.0);
    knobs(table, track, device, session, color, &[(duck::AMOUNT, "Amount"), (duck::LENGTH, "Length"), (duck::CURVE, "Curve"), (duck::ATTACK, "Attack"), (duck::THRESHOLD, "Threshold"), (duck::KEY_LOW, "Key Low"), (duck::KEY_HIGH, "Key High"), (duck::BELOW, "Below")]);
    table.note("Drag the dot for depth, the ring for the curve");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scope_scrolls_steadily_while_probes_arrive_in_bursts() {
        let mut clock = Clock::default();
        let (mut seen, mut next_burst) = (0u64, 0.0);
        let mut steps = Vec::new();
        let mut last = 0.0;
        for frame in 0..300 {
            let now = 1.0 + frame as f64 / 60.0;
            while next_burst <= now {
                seen += 8;
                next_burst += 512.0 / 48000.0;
            }
            let position = clock.advance(seen, now, true);
            assert!(position <= seen as f64 && position >= last, "the clock never runs ahead or backwards");
            if frame > 60 {
                steps.push(position - last);
            }
            last = position;
        }
        let mean = steps.iter().sum::<f64>() / steps.len() as f64;
        let worst = steps.iter().map(|s| (s - mean).abs()).fold(0.0, f64::max);
        assert!((mean - 12.5).abs() < 0.5, "advances at the probe rate: {mean}");
        assert!(worst < mean * 0.25, "per-frame steps stay even ({worst:.2} off a {mean:.2} mean), unlike the 8/16 burst pattern");
    }
}
