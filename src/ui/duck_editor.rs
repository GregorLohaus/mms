use eframe::egui::{self, Align2, FontId, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use super::devices::{duck_graph, sidechain_picker};
use super::synth_editor::{knob, panel};
use super::theme;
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
/// estimate of the probe rate that trails the newest probe slightly, and the level scale falls slowly.
#[derive(Clone, Copy, Default)]
struct Clock {
    position: f64,
    rate: f64,
    anchor: (u64, f64),
    time: f64,
    level: f32,
}

impl Clock {
    fn advance(&mut self, seen: u64, now: f64, playing: bool) -> f64 {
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

/// A scrolling view of a device's input and output, optionally with the sidechain below and the
/// gain it applied drawn on top. Effect editors share it.
#[allow(clippy::too_many_arguments)]
pub(super) fn scope(ui: &mut Ui, device: Uid, history: Option<&std::collections::VecDeque<Probe>>, seen: u64, playing: bool, size: egui::Vec2, sidechain: bool, gain_line: bool) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::bg());
    let inner = rect.shrink2(vec2(8.0, 8.0));
    let lane = if sidechain { Rect::from_min_max(pos2(inner.left(), inner.bottom() - 34.0), inner.max) } else { Rect::from_min_max(pos2(inner.left(), inner.bottom()), inner.max) };
    let plot = Rect::from_min_max(inner.min, pos2(inner.right(), if sidechain { lane.top() - 8.0 } else { inner.bottom() }));
    let mid = plot.center().y;
    painter.line_segment([pos2(plot.left(), mid), pos2(plot.right(), mid)], Stroke::new(1.0_f32, theme::grid_sub()));
    if sidechain {
        painter.line_segment([pos2(lane.left(), lane.top() - 4.0), pos2(lane.right(), lane.top() - 4.0)], Stroke::new(1.0_f32, theme::separator()));
    }
    let Some(history) = history.filter(|h| !h.is_empty()) else {
        painter.text(plot.center(), Align2::CENTER_CENTER, "Play the song to see the sidechain and the ducked result", FontId::proportional(12.0), theme::text_dim());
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
    if sidechain {
        super::waveform::paint(&painter.with_clip_rect(lane), band(lane), bars(&|p| [-1.0, -1.0 + 2.0 * db(p.key)]), theme::arm().gamma_multiply(0.8));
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
    if sidechain {
        painter.text(lane.left_top() + vec2(2.0, -2.0), Align2::LEFT_TOP, "SIDECHAIN", FontId::proportional(9.0), theme::arm().gamma_multiply(0.8));
    }
}

fn legend(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        for (color, label) in [(theme::arm(), "Sidechain"), (theme::text_dim(), "Input"), (theme::solo(), "Output"), (theme::text(), "Gain")] {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().rect_filled(Rect::from_center_size(r.center(), vec2(10.0, 4.0)), 1.0, color);
                ui.label(RichText::new(label).size(10.5).color(theme::text_dim()));
            });
        }
    });
}

pub fn body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, sources: &[(Uid, String)]) {
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    let color = theme::solo();
    panel(ui, WIDTH, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("SIDECHAIN").strong().size(12.0).color(theme::text()));
            if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
                sidechain_picker(ui, d, sources);
            }
            ui.add_space(12.0);
            legend(ui);
        });
        let seen = session.probes_seen.get(&device).copied().unwrap_or(0);
        scope(ui, device, session.probes.get(&device), seen, session.transport.playing, vec2(WIDTH, SCOPE_H), true, true);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(300.0);
                ui.label(RichText::new("Drag the dot for depth, the ring for the curve").size(10.5).color(theme::text_dim()));
                let live = session.probes.get(&device).and_then(|h| h.back().copied()).filter(|_| session.transport.playing);
                duck_graph(ui, track, device, color, live, 92.0);
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, label) in [(duck::AMOUNT, "Amount"), (duck::LENGTH, "Length"), (duck::CURVE, "Curve"), (duck::ATTACK, "Attack"), (duck::THRESHOLD, "Threshold")] {
                    knob(ui, track, device, i, label, color, session);
                }
            });
        });
    });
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
