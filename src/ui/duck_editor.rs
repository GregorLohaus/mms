use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};

use super::devices::{duck_graph, sidechain_row};
use super::synth_editor::knobs;
use super::theme;
use super::widgets::{self, Table};
use crate::audio::Probe;
use crate::model::{Track, Uid, duck};
use crate::session::Session;

const WIDTH: f32 = 720.0;
const SCOPE_H: f32 = 190.0;

/// What a device hears, below what comes in and goes out in its `scope`: in dB, from `floor` to 0.
pub(super) struct Lane<'a> {
    pub name: &'a str,
    pub height: f32,
    pub floor: f32,
    /// Levels it is measured against, in dB, each a line across it.
    pub marks: &'a [(f32, Color32)],
}

/// A Ducker's: its sidechain.
const SIDECHAIN: Lane<'static> = Lane { name: "SIDECHAIN", height: 34.0, floor: -48.0, marks: &[] };

impl Lane<'_> {
    /// How far up it `db` is, 0 to 1.
    fn share(&self, db: f32) -> f32 {
        (1.0 - db / self.floor).clamp(0.0, 1.0)
    }
}

/// The scope's own clock. Probes arrive in audio-callback bursts, so the picture scrolls on a steady
/// estimate of the probe rate that trails the newest probe slightly, and the level scale falls slowly.
#[derive(Clone, Copy, Default)]
pub(super) struct Clock {
    position: f64,
    rate: f64,
    anchor: (u64, f64),
    time: f64,
    level: f32,
}

impl Clock {
    pub(super) fn advance(&mut self, seen: u64, now: f64, playing: bool) -> f64 {
        let newest = seen as f64;
        if self.time == 0.0 || self.position > newest || newest - self.position > crate::audio::PROBE_HISTORY as f64 {
            *self = Self { position: newest, anchor: (seen, now), time: now, ..*self };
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

/// A device's input and output across `table`, scrolling by as it plays, optionally with the
/// sidechain below and the gain it applied drawn on top. Effect editors share it.
pub(super) fn scope(table: &mut Table<'_>, device: Uid, session: &Session, height: f32, sidechain: bool, gain_line: bool) {
    let hint = if sidechain { "Play the song or a note to see the sidechain and the ducked result" } else { "Play the song or a note to see what comes in and goes out" };
    scope_over(table, device, session, height, sidechain.then_some(SIDECHAIN), gain_line, hint);
}

/// A `scope` with what the device hears in a lane of its own below; `hint` is what it says before
/// there is anything to see.
pub(super) fn scope_over(table: &mut Table<'_>, device: Uid, session: &Session, height: f32, heard: Option<Lane<'_>>, gain_line: bool, hint: &str) {
    let (history, playing) = (session.probes.get(&device), session.hearing(device));
    let seen = session.probes_seen.get(&device).copied().unwrap_or(0);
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
    let Some(history) = history.filter(|h| !h.is_empty()) else {
        widgets::placeholder(&painter, plot, hint);
        return;
    };
    let id = ui.id().with(("duck_scope", device));
    let mut clock: Clock = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let position = clock.advance(seen, ui.input(|i| i.time), playing);

    // Columns hold a fixed number of probes counted from the very first one, so a column's contents
    // never change as the picture scrolls; only the newest column fills up.
    let px = 1.0 / ui.ctx().pixels_per_point();
    let columns = super::waveform::columns_for(&painter, plot);
    let per = (crate::audio::PROBE_HISTORY / columns).max(1) as u64;
    let oldest = seen.saturating_sub(history.len() as u64);
    let end = position / per as f64;
    let shift = end.fract() as f32 * px;
    let last = end.floor() as i64;
    let mut buckets: Vec<Option<Probe>> = Vec::with_capacity(columns + 1);
    for c in 0..=columns as i64 {
        let b = last - columns as i64 + c;
        let (a, z) = ((b.max(0) as u64 * per).max(oldest), ((b + 1).max(0) as u64 * per).min(seen).min(position.ceil() as u64));
        if b < 0 || z <= a {
            buckets.push(None);
            continue;
        }
        let mut p = Probe { gain: 1.0, ..Default::default() };
        for s in history.range((a - oldest) as usize..(z - oldest) as usize) {
            p.key = p.key.max(s.key);
            p.input = p.input.max(s.input);
            p.output = p.output.max(s.output);
            p.gain = p.gain.min(s.gain);
        }
        buckets.push(Some(p));
    }
    let frame_peak = buckets.iter().flatten().fold(1e-4f32, |m, p| m.max(p.input).max(p.output));
    clock.level = frame_peak.max(clock.level * (1.0 - (ui.input(|i| i.stable_dt) * 0.7).min(1.0)));
    ui.data_mut(|d| d.insert_temp(id, clock));
    let lin = |v: f32| (v / clock.level).clamp(0.0, 1.0) * 0.96;
    let bars = |f: &dyn Fn(&Probe) -> [f32; 2]| buckets.iter().map(|b| b.as_ref().map_or(super::waveform::GAP, f)).collect::<Vec<_>>();
    let band = |r: Rect| Rect::from_min_max(pos2(r.left() - shift, r.top()), pos2(r.left() - shift + (columns + 1) as f32 * px, r.bottom()));
    let clipped = painter.with_clip_rect(plot);
    super::waveform::paint(&clipped, band(plot), bars(&|p| [-lin(p.input), lin(p.input)]), theme::text_dim().gamma_multiply(0.7));
    super::waveform::paint(&clipped, band(plot), bars(&|p| [-lin(p.output), lin(p.output)]), theme::solo().gamma_multiply(0.9));
    if let Some(heard) = &heard {
        super::waveform::paint(&painter.with_clip_rect(lane), band(lane), bars(&|p| [-1.0, -1.0 + 2.0 * heard.share(20.0 * p.key.max(1e-6).log10())]), theme::arm().gamma_multiply(0.8));
        for (level, color) in heard.marks {
            painter.hline(lane.x_range(), lane.bottom() - heard.share(*level) * lane.height(), Stroke::new(1.0_f32, *color));
        }
    }
    let gain: Vec<_> = buckets
        .iter()
        .enumerate()
        .filter_map(|(c, b)| b.map(|p| pos2(plot.left() - shift + (c as f32 + 0.5) * px, plot.top() + (1.0 - p.gain) * plot.height())))
        .collect();
    if gain_line {
        clipped.add(egui::Shape::line(gain, Stroke::new(1.6_f32, theme::text())));
    }
    painter.line_segment([pos2(inner.right(), inner.top()), pos2(inner.right(), inner.bottom())], Stroke::new(1.0_f32, theme::playhead().gamma_multiply(0.5)));
    if playing {
        ui.ctx().request_repaint();
    }
    if gain_line {
        let latest = history.back().copied().unwrap_or_default();
        let reduction = 20.0 * latest.gain.max(1e-4).log10();
        painter.text(
            rect.right_top() + vec2(-10.0, 8.0),
            Align2::RIGHT_TOP,
            if reduction > -0.05 { "0.0 dB".to_string() } else { format!("{reduction:.1} dB") },
            FontId::monospace(11.0),
            if latest.gain < 0.98 { theme::text() } else { theme::text_dim() },
        );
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

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, sources: &[(crate::model::Sidechain, String)]) {
    table.set_width(WIDTH);
    let color = theme::solo();
    sidechain_row(table, track, device, sources, |ui, _| {
        widgets::at_end(ui, |ui| legend(ui, "Sidechain"));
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
