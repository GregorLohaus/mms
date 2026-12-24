//! A filter as the Auto Filter's and the instruments' editors draw it: how loud it passes each
//! frequency, and a dot in that to drag, its cutoff across and its resonance up.

use eframe::egui::{Painter, Pos2, Rect, Stroke, pos2, vec2};

use super::response::Response;
use super::spectrum::{log_x, x_hz};
use crate::audio::filter::response;
use crate::audio::oversample::FASTEST;
use crate::model::filter::COMB;

/// From how far down its slopes to how far up its peak a filter's curve shows, in dB.
pub(super) const RANGE: [f32; 2] = [-42.0, 24.0];

/// Where in the plot the dot is at no resonance and at all of it, as shares of its height from its foot.
const DOT: [f32; 2] = [0.1, 0.8];

/// One of `model::filter::KINDS` at a cutoff in Hz, its resonance and how much of it there is in the
/// sound from 0 to 1, as it runs for an output at `rate`.
#[derive(Clone, Copy)]
pub(super) struct Drawn {
    pub kind: usize,
    pub cutoff: f32,
    pub resonance: f32,
    pub mix: f32,
    pub rate: f32,
}

impl Drawn {
    pub fn paint(&self, painter: &Painter, plot: &Response, stroke: Stroke) {
        let mut freqs = plot.freqs();
        if self.kind == COMB {
            // At each peak and between each two: a point apart they would fall between the points.
            freqs.extend((1..).map(|k| k as f32 * self.cutoff * 0.5).take_while(|hz| *hz < 20000.0));
            freqs.sort_by(f32::total_cmp);
        }
        let rate = (self.rate as usize * FASTEST) as f64;
        let gains: Vec<f32> = response(self.kind, self.cutoff as f64, self.resonance as f64, rate, &freqs)
            .into_iter()
            .map(|passed| 20.0 * ((passed - 1.0) * self.mix as f64 + 1.0).norm().max(1e-6).log10() as f32)
            .collect();
        plot.paint(painter, &freqs, &gains, stroke);
    }

    /// Where its dot is in a plot `rect`.
    pub fn dot(&self, rect: Rect) -> Pos2 {
        pos2(log_x(rect, self.cutoff), rect.bottom() - (DOT[0] + self.resonance * (DOT[1] - DOT[0])) * rect.height())
    }
}

/// The cutoff in Hz and the resonance from 0 to 1 that have a filter's dot at `pos`.
pub(super) fn dropped(rect: Rect, pos: Pos2) -> (f32, f32) {
    (x_hz(rect, pos.x), (((rect.bottom() - pos.y) / rect.height() - DOT[0]) / (DOT[1] - DOT[0])).clamp(0.0, 1.0))
}

/// Ticks at the top of a plot, one for each of `sides`, over the cutoffs `now`.
pub(super) fn ticks(painter: &Painter, rect: Rect, now: [f32; 2], sides: [eframe::egui::Color32; 2]) {
    // The left's over the right's, narrower, so where they are the same both show.
    for (side, width) in [(1, 5.0_f32), (0, 2.5)] {
        let top = pos2(log_x(rect, now[side]).clamp(rect.left() + 3.0, rect.right() - 3.0), rect.top());
        painter.line_segment([top, top + vec2(0.0, 6.0)], Stroke::new(width, sides[side]));
    }
}
