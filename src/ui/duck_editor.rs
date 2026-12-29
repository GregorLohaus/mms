use eframe::egui::{self, Align2, Color32, FontId, Painter, Rect, Response, Sense, Stroke, Ui, pos2, vec2};

use super::axis::SongTime;
use super::devices::{duck_graph, sidechain_row};
use super::fx_editor::lookahead_row;
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::waveform::{self, Column, Tint, Until};
use super::widgets::{self, Table};
use crate::audio::Probe;
use crate::model::{Track, Uid, duck};
use crate::session::Session;

const WIDTH: f32 = 720.0;
const SCOPE_H: f32 = 190.0;
/// How many probes the gain is read over where it follows a waveform: at 48 kHz 50 ms, a low tone's cycle.
const CYCLES: usize = 38;

/// What a device goes by (its probes' `key`), in dB: below what comes in and goes out in its `scope`, or
/// in a graph of its own (see `detector`).
pub(super) struct Lane<'a> {
    pub name: &'a str,
    pub height: f32,
    /// The levels at its foot and at its top.
    pub range: [f32; 2],
    /// Levels it is measured against, each a line across it.
    pub marks: &'a [(f32, Color32)],
}

/// A Ducker's: its sidechain.
const SIDECHAIN: Lane<'static> = Lane { name: "SIDECHAIN", height: 34.0, range: [-48.0, 0.0], marks: &[] };

impl Lane<'_> {
    /// How far up it `db` is, 0 to 1.
    fn share(&self, db: f32) -> f32 {
        ((db - self.range[0]) / (self.range[1] - self.range[0])).clamp(0.0, 1.0)
    }

    /// Where that is across `rect`.
    fn y(&self, rect: Rect, db: f32) -> f32 {
        rect.bottom() - self.share(db) * rect.height()
    }

    /// Its marks, across `rect`.
    fn mark(&self, painter: &Painter, rect: Rect) {
        for (level, color) in self.marks {
            painter.hline(rect.x_range(), self.y(rect, *level), Stroke::new(1.0_f32, *color));
        }
    }
}

/// A level a device goes by, in dB.
pub(super) fn heard_db(p: &Probe) -> f32 {
    20.0 * p.key.max(1e-6).log10()
}

/// What a device said last; where its gain follows a waveform, how far that and its key went within
/// their last few cycles.
pub(super) fn lately(session: &Session, device: Uid) -> Option<Probe> {
    let said = session.probes.get(&device)?;
    let last = *said.back()?;
    let back = if last.most > 0.0 { CYCLES } else { 1 };
    Some(said.iter().rev().take(back).fold(last, |all, p| Probe { gain: all.gain.min(p.gain), key: all.key.max(p.key), ..all }))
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
    /// Where they are.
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
        let columns = waveform::columns_for(painter, plot);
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
            let mut p = Probe { gain: 1.0, ..Default::default() };
            for s in history.range((a - oldest) as usize..(z - oldest) as usize) {
                p.key = p.key.max(s.key);
                p.input = p.input.max(s.input);
                p.output = p.output.max(s.output);
                p.gain = p.gain.min(s.gain);
                p.most = p.most.max(s.most);
            }
            probes.push(Some(p));
        }
        let left = plot.left() - shift;
        Some(Self { probes, rect: Rect::from_min_max(pos2(left, plot.top()), pos2(left + (columns + 1) as f32 * px, plot.bottom())), first: left + 0.5 * px, apart: px })
    }

    /// A wave from as low to as high as `f` says it went, from -1 to 1.
    fn wave(&self, painter: &Painter, f: impl Fn(&Probe) -> Option<[f32; 2]>, color: Color32) {
        waveform::trace(painter, self.rect, Tint::Flat(color), |across| {
            across.map(|x| {
                let k = ((x - self.rect.left()) / self.apart).floor();
                let probe = if k >= 0.0 { self.probes.get(k as usize) } else { None };
                probe.and_then(Option::as_ref).and_then(&f).map_or(Column::GAP, Column::of)
            })
        });
    }

    /// Fills from and to the heights `f` gives for each, across all of its width.
    fn area(&self, painter: &Painter, f: impl Fn(&Probe) -> [f32; 2], color: Color32) {
        let there: Vec<_> = self.probes.iter().enumerate().collect();
        for part in there.split(|(_, b)| b.is_none()) {
            let ends: Vec<_> = part.iter().filter_map(|(c, b)| Some((self.first + *c as f32 * self.apart, f(b.as_ref()?)))).collect();
            let (Some(first), Some(last)) = (ends.first(), ends.last()) else { continue };
            let sides = [(first.0 - 0.5 * self.apart, first.1), (last.0 + 0.5 * self.apart, last.1)];
            let [from, to] = [0, 1].map(|end| sides[..1].iter().chain(&ends).chain(&sides[1..]).map(|(x, y)| pos2(*x, y[end])).collect::<Vec<_>>());
            waveform::area(painter, &from, Until::Line(&to), color);
        }
    }

    /// A line through each `y` gives a height for.
    fn line(&self, y: impl Fn(&Probe) -> Option<f32>, stroke: Stroke) -> egui::Shape {
        egui::Shape::line(self.probes.iter().enumerate().filter_map(|(c, b)| Some(pos2(self.first + c as f32 * self.apart, y(b.as_ref()?)?))).collect(), stroke)
    }
}

/// A `Lane` in a graph of its own.
pub(super) struct Detector<'a> {
    pub painter: Painter,
    pub response: Response,
    /// Where the level is drawn: right of its scale, and under a line for what the caller has to say.
    plot: Rect,
    lane: &'a Lane<'a>,
}

impl Detector<'_> {
    pub fn y(&self, db: f32) -> f32 {
        self.lane.y(self.plot, db)
    }

    pub fn db(&self, y: f32) -> f32 {
        let [foot, top] = self.lane.range;
        foot + ((self.plot.bottom() - y) / self.plot.height()).clamp(0.0, 1.0) * (top - foot)
    }
}

/// What a device goes by across `table`, scrolling by as it plays, with its scale beside it, and lit
/// where it is over one of the lane's marks, which the caller may put handles on.
pub(super) fn detector<'a>(table: &mut Table<'_>, device: Uid, session: &Session, lane: &'a Lane<'a>, hint: &str) -> Detector<'a> {
    let (painter, response) = table.graph(lane.name, lane.height, Sense::drag());
    let ui = table.ui();
    let plot = Rect::from_min_max(response.rect.min + vec2(26.0, 20.0), response.rect.max);
    let graph = Detector { painter, response, plot, lane };
    for db in (lane.range[0] as i32 + 1..lane.range[1] as i32).filter(|db| db % 12 == 0) {
        let y = graph.y(db as f32);
        graph.painter.hline(plot.x_range(), y, Stroke::new(1.0_f32, theme::grid_sub()));
        graph.painter.text(pos2(plot.left() - 4.0, y), Align2::RIGHT_CENTER, format!("{db}"), FontId::proportional(9.0), theme::text_dim());
    }
    let Some(columns) = Columns::of(ui, &graph.painter, plot, device, session, ui.id().with(("detector", device))) else {
        widgets::placeholder(&graph.painter, plot, hint);
        lane.mark(&graph.painter, plot);
        return graph;
    };
    let clipped = graph.painter.with_clip_rect(plot);
    columns.area(&clipped, |p| [plot.bottom(), graph.y(heard_db(p))], theme::text_dim().gamma_multiply(0.6));
    for (level, color) in lane.marks {
        columns.area(&clipped, |p| [*level, heard_db(p).max(*level)].map(|db| graph.y(db)), *color);
    }
    lane.mark(&graph.painter, plot);
    graph
}

/// A device's input and output across `table`, scrolling by as it plays, optionally with the
/// sidechain below and the gain it applied drawn on top. Effect editors share it.
pub(super) fn scope(table: &mut Table<'_>, device: Uid, session: &Session, height: f32, sidechain: bool, gain_line: bool) {
    let hint = if sidechain { "Play the song or a note to see the sidechain and the ducked result" } else { "Play the song or a note to see what comes in and goes out" };
    scope_over(table, device, session, height, sidechain.then_some(SIDECHAIN), gain_line, hint);
}

/// A `scope` with what the device hears in a lane of its own below; `hint` is what it says before
/// there is anything to see.
pub(super) fn scope_over(table: &mut Table<'_>, device: Uid, session: &Session, height: f32, heard: Option<Lane<'_>>, gain_line: bool, hint: &str) {
    let (painter, graph) = table.graph("Levels", height, Sense::hover());
    let (ui, rect) = (table.ui(), graph.rect);
    let inner = rect.shrink2(vec2(8.0, 8.0));
    let lane = Rect::from_min_max(pos2(inner.left(), inner.bottom() - heard.as_ref().map_or(0.0, |h| h.height)), inner.max);
    let plot = Rect::from_min_max(inner.min, pos2(inner.right(), if heard.is_some() { lane.top() - 8.0 } else { inner.bottom() }));
    let mid = plot.center().y;
    painter.line_segment([pos2(plot.left(), mid), pos2(plot.right(), mid)], Stroke::new(1.0_f32, theme::grid_sub()));
    if heard.is_some() {
        painter.line_segment([pos2(lane.left(), lane.top() - 4.0), pos2(lane.right(), lane.top() - 4.0)], Stroke::new(1.0_f32, theme::separator()));
    }
    let id = ui.id().with(("duck_scope", device));
    let Some(columns) = Columns::of(ui, &painter, plot, device, session, id) else {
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
    let far = |v: f32| Some([-lin(v), lin(v)]);
    columns.wave(&clipped, |p| far(p.input), theme::text_dim().gamma_multiply(0.7));
    columns.wave(&clipped, |p| far(p.output), theme::solo().gamma_multiply(0.9));
    if let Some(heard) = &heard {
        columns.area(&painter.with_clip_rect(lane), |p| [lane.bottom(), heard.y(lane, heard_db(p))], theme::arm().gamma_multiply(0.8));
        heard.mark(&painter, lane);
    }
    if gain_line {
        // Where it follows a waveform it goes up and down within a column: all of the way it goes.
        columns.wave(&clipped, |p| (p.most > 0.0).then(|| [p.gain, p.most].map(|g| 2.0 * g - 1.0)), theme::text().gamma_multiply(0.45));
        clipped.add(columns.line(|p| (p.most == 0.0).then(|| plot.top() + (1.0 - p.gain) * plot.height()), Stroke::new(1.6_f32, theme::text())));
    }
    painter.line_segment([pos2(inner.right(), inner.top()), pos2(inner.right(), inner.bottom())], Stroke::new(1.0_f32, theme::playhead().gamma_multiply(0.5)));
    if gain_line {
        let gain = lately(session, device).unwrap_or_default().gain;
        let reduction = 20.0 * gain.max(1e-4).log10();
        let said = if reduction > -0.05 { "0.0 dB".to_string() } else { format!("{reduction:.1} dB") };
        let said = painter.layout_no_wrap(said, FontId::monospace(11.0), if gain < 0.98 { theme::text() } else { theme::text_dim() });
        let at = Align2::RIGHT_TOP.anchor_size(rect.right_top() + vec2(-10.0, 8.0), said.size());
        painter.rect_filled(at.expand(2.0), 0.0, theme::bg().gamma_multiply(0.75));
        painter.galley(at.min, said, theme::text());
    }
    if let Some(heard) = heard {
        painter.text(lane.left_top() + vec2(2.0, -2.0), Align2::LEFT_TOP, heard.name, FontId::proportional(9.0), theme::arm().gamma_multiply(0.8));
    }
}

/// What the colours in the scope are, from the last to the first: at the end of its row.
pub(super) fn legend(ui: &mut Ui, heard: &str) {
    for (color, label) in [(theme::text(), "Gain"), (theme::solo(), "Output"), (theme::text_dim(), "Input"), (theme::arm(), heard)] {
        widgets::caption_cell_of(ui, color, label);
    }
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, time: &SongTime, tempo: f64, sources: &crate::model::KeySources) {
    table.set_width(WIDTH);
    let playhead = session.transport.playhead;
    let color = theme::solo();
    sidechain_row(table, track, device, sources, |ui| {
        widgets::at_end(ui, |ui| legend(ui, "Sidechain"));
    });
    scope(table, device, session, SCOPE_H, true, true);
    duck_graph(table, track, device, color, session, time, tempo, 120.0);
    let is = |track: &Track, index: usize| value(track, device, index, playhead).round() as usize;
    let mut pick = |table: &mut Table<'_>, track: &mut Track, name: &str, index: usize, labels: &[&str], about: &str| {
        table.heading_with(name, |ui| {
            if choice(ui, track, device, index, labels, color) {
                session.action_label = Some("Ducker".into());
            }
            widgets::explain_cell(ui, about);
        });
    };
    let ring = is(track, duck::MODE) == duck::RING;
    let about = if ring {
        "The sound makes room for the sidechain's own wave, sample by sample: at 100% and with nothing cut, the two together never go past full scale. The picture is how far it is turned down wherever that wave is, from its lowest to its highest. Drag it for the depth. With a Lookahead it is down already when a peak comes and slides from one to the next: smoother, turned down more between them, and as late, which the rest of the song waits for"
    } else {
        "Each hit of the sidechain plays the curve over the Length: at its top the sound is as it came, at its foot down by the Amount. Click to add a point, drag to move one, Alt-click to take it away, Alt-drag between two to bend the line, right-click a point for its shape"
    };
    pick(table, track, "Mode", duck::MODE, &duck::MODES, about);
    if !ring {
        pick(table, track, "Sync", duck::SYNC, &["Off", "On"], "On, the Length is a note value at the song's tempo, and the curve ends that long after the hit");
    }
    if ring {
        lookahead_row(table, track, device, duck::LOOKAHEAD, session, color);
    }
    let synced = is(track, duck::SYNC) == 1;
    let all = [(duck::AMOUNT, "Amount"), (duck::LENGTH, "Length"), (duck::DIVISION, "Division"), (duck::FEEL, "Feel"), (duck::THRESHOLD, "Threshold"), (duck::KEY_LOW, "Key Low"), (duck::KEY_HIGH, "Key High"), (duck::BELOW, "Below")];
    let used: Vec<(usize, &str)> = all.into_iter().filter(|(index, _)| duck::in_use(is(track, duck::MODE), synced, *index)).collect();
    knobs(table, track, device, session, color, &used);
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
