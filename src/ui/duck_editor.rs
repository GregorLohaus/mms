use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use super::devices::{duck_graph, sidechain_picker};
use super::synth_editor::{knob, panel};
use super::theme;
use crate::audio::Probe;
use crate::model::{Track, Uid, duck};
use crate::session::Session;

const WIDTH: f32 = 720.0;
const SCOPE_H: f32 = 190.0;
const KEY: Color32 = Color32::from_rgb(204, 102, 102);
const INPUT: Color32 = Color32::from_rgb(136, 141, 149);
const OUTPUT: Color32 = Color32::from_rgb(129, 162, 190);

fn db(level: f32) -> f32 {
    if level <= 1e-6 {
        return 0.0;
    }
    ((20.0 * level.log10() + 48.0) / 48.0).clamp(0.0, 1.0)
}

fn scope(ui: &mut Ui, history: Option<&std::collections::VecDeque<Probe>>) {
    let (rect, _) = ui.allocate_exact_size(vec2(WIDTH, SCOPE_H), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::BG);
    let inner = rect.shrink2(vec2(8.0, 8.0));
    let lane = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 34.0), inner.max);
    let plot = Rect::from_min_max(inner.min, pos2(inner.right(), lane.top() - 8.0));
    let mid = plot.center().y;
    painter.line_segment([pos2(plot.left(), mid), pos2(plot.right(), mid)], Stroke::new(1.0, theme::GRID_SUB));
    painter.line_segment([pos2(lane.left(), lane.top() - 4.0), pos2(lane.right(), lane.top() - 4.0)], Stroke::new(1.0, theme::SEPARATOR));
    let Some(history) = history.filter(|h| !h.is_empty()) else {
        painter.text(plot.center(), Align2::CENTER_CENTER, "Play the song to see the sidechain and the ducked result", FontId::proportional(12.0), theme::TEXT_DIM);
        return;
    };
    let columns = plot.width() as usize;
    let per = (history.len() as f32 / columns as f32).max(1.0);
    let start = history.len().saturating_sub((per * columns as f32) as usize);
    let half = plot.height() * 0.48;
    let loudest = history.range(start..).fold(1e-4f32, |m, p| m.max(p.input).max(p.output));
    let lin = |v: f32| (v / loudest).clamp(0.0, 1.0);
    let mut gain = Vec::with_capacity(columns);
    for c in 0..columns {
        let a = start + (c as f32 * per) as usize;
        if a >= history.len() {
            break;
        }
        let b = (start + ((c + 1) as f32 * per) as usize).min(history.len()).max(a + 1);
        let mut p = Probe { gain: 1.0, ..Default::default() };
        for s in history.range(a..b) {
            p.key = p.key.max(s.key);
            p.input = p.input.max(s.input);
            p.output = p.output.max(s.output);
            p.gain = p.gain.min(s.gain);
        }
        let x = plot.left() + c as f32 + 0.5;
        let i = lin(p.input) * half;
        painter.line_segment([pos2(x, mid - i), pos2(x, mid + i)], Stroke::new(1.0, INPUT.gamma_multiply(0.7)));
        let o = lin(p.output) * half;
        painter.line_segment([pos2(x, mid - o), pos2(x, mid + o)], Stroke::new(1.0, OUTPUT.gamma_multiply(0.9)));
        let k = db(p.key) * lane.height();
        painter.line_segment([pos2(x, lane.bottom()), pos2(x, lane.bottom() - k)], Stroke::new(1.0, KEY.gamma_multiply(0.8)));
        gain.push(pos2(x, plot.top() + (1.0 - p.gain) * plot.height()));
    }
    painter.add(egui::Shape::line(gain, Stroke::new(1.6, theme::TEXT)));
    painter.line_segment([pos2(inner.right(), inner.top()), pos2(inner.right(), inner.bottom())], Stroke::new(1.0, theme::PLAYHEAD.gamma_multiply(0.5)));
    let latest = history.back().copied().unwrap_or_default();
    let reduction = 20.0 * latest.gain.max(1e-4).log10();
    painter.text(
        rect.right_top() + vec2(-10.0, 8.0),
        Align2::RIGHT_TOP,
        if reduction > -0.05 { "0.0 dB".to_string() } else { format!("{reduction:.1} dB") },
        FontId::monospace(11.0),
        if latest.gain < 0.98 { theme::TEXT } else { theme::TEXT_DIM },
    );
    painter.text(lane.left_top() + vec2(2.0, -2.0), Align2::LEFT_TOP, "SIDECHAIN", FontId::proportional(9.0), KEY.gamma_multiply(0.8));
}

fn legend(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        for (color, label) in [(KEY, "Sidechain"), (INPUT, "Input"), (OUTPUT, "Output"), (theme::TEXT, "Gain")] {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().rect_filled(Rect::from_center_size(r.center(), vec2(10.0, 4.0)), 1.0, color);
                ui.label(RichText::new(label).size(10.5).color(theme::TEXT_DIM));
            });
        }
    });
}

pub fn body(ui: &mut Ui, track: &mut Track, device: Uid, session: &mut Session, sources: &[(Uid, String)]) {
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    let color = OUTPUT;
    panel(ui, WIDTH, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("SIDECHAIN").strong().size(12.0).color(theme::TEXT));
            if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
                sidechain_picker(ui, d, sources);
            }
            ui.add_space(12.0);
            legend(ui);
        });
        scope(ui, session.probes.get(&device));
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(300.0);
                ui.label(RichText::new("Drag the dot for depth, the ring for the curve").size(10.5).color(theme::TEXT_DIM));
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
