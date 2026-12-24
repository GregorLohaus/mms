//! A plot of what a device does to each frequency: from 20 Hz to 20 kHz across, its gain in dB up
//! and down. The editors of the EQs, Phaser, Multiband and De-esser draw theirs in it, and what draws a
//! filter (`filter_plot`).

use eframe::egui::{self, Pos2, Rect, Shape, Stroke, pos2};

use super::spectrum::{frequency_grid, log_x, x_hz};
use super::theme;

pub(super) struct Response {
    rect: Rect,
    /// The gain at its foot and at its top, in dB.
    range: [f32; 2],
}

impl Response {
    /// One across `rect` reaching over `range`, its grid painted: a line every 12 dB, the one the
    /// sound is untouched at standing out.
    pub(super) fn new(painter: &egui::Painter, rect: Rect, range: [f32; 2]) -> Self {
        frequency_grid(painter, rect);
        let plot = Self::bare(rect, range);
        let lines = (range[0] / 12.0).floor() as i32 + 1..(range[1] / 12.0).ceil() as i32;
        for db in lines.map(|k| k as f32 * 12.0) {
            let y = plot.db_y(db);
            painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0_f32, if db == 0.0 { theme::grid_bar() } else { theme::grid_sub() }));
        }
        plot
    }

    /// One without its grid, for where there is no room for it.
    pub(super) fn bare(rect: Rect, range: [f32; 2]) -> Self {
        Self { rect, range }
    }

    pub(super) fn db_y(&self, db: f32) -> f32 {
        let [least, most] = self.range;
        self.rect.bottom() - (db - least) / (most - least) * self.rect.height()
    }

    pub(super) fn y_db(&self, y: f32) -> f32 {
        let [least, most] = self.range;
        (least + (self.rect.bottom() - y) / self.rect.height() * (most - least)).clamp(least, most)
    }

    /// The frequencies to draw a curve at, a point apart.
    pub(super) fn freqs(&self) -> Vec<f32> {
        (0..=self.rect.width() as usize).map(|i| x_hz(self.rect, self.rect.left() + i as f32)).collect()
    }

    /// The curve through the gain of each of `freqs`, in dB; what is past the plot stays a little
    /// past it.
    pub(super) fn line(&self, freqs: &[f32], gains: &[f32]) -> Vec<Pos2> {
        let [least, most] = self.range;
        let past = (most - least) * 0.1;
        freqs.iter().zip(gains).map(|(hz, db)| pos2(log_x(self.rect, *hz), self.db_y(db.clamp(least - past, most + past)))).collect()
    }

    /// The same, painted.
    pub(super) fn paint(&self, painter: &egui::Painter, freqs: &[f32], gains: &[f32], stroke: Stroke) {
        painter.add(Shape::line(self.line(freqs, gains), stroke));
    }
}
