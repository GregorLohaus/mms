//! A graph of what comes in, across, against what goes out, up, both over one range: a device's
//! curve, with where it has what it hears now.

use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, pos2, vec2};

use super::theme;
use super::waveform::{Until, area};
use super::widgets::Table;

/// The graph, square, with what passes as it came for a line from corner to corner.
pub(super) struct Transfer {
    pub painter: Painter,
    pub response: Response,
    rect: Rect,
    low: f32,
    high: f32,
}

impl Transfer {
    /// From `low` to `high` each way, with a line at every `step` between.
    pub fn new(table: &mut Table<'_>, [low, high]: [f32; 2], step: f32) -> Self {
        let (painter, response) = table.graph("Curve", table.width(), Sense::drag());
        let graph = Self { painter, rect: response.rect, response, low, high };
        for at in (1..).map(|k| ((low / step).floor() + k as f32) * step).take_while(|at| *at < high) {
            let stroke = Stroke::new(1.0_f32, theme::grid_sub());
            graph.painter.line_segment([graph.at(at, high), graph.at(at, low)], stroke);
            graph.painter.line_segment([graph.at(low, at), graph.at(high, at)], stroke);
        }
        graph.painter.line_segment([graph.rect.left_bottom(), graph.rect.right_top()], Stroke::new(1.0_f32, theme::grid_beat()));
        graph
    }

    pub fn at(&self, input: f32, output: f32) -> Pos2 {
        let share = |v: f32| (v - self.low) / (self.high - self.low);
        pos2(self.rect.left() + share(input) * self.rect.width(), self.rect.bottom() - share(output) * self.rect.height())
    }

    /// What `pos` stands for: coming in, and going out.
    pub fn levels(&self, pos: Pos2) -> (f32, f32) {
        let value = |share: f32| self.low + share * (self.high - self.low);
        (value((pos.x - self.rect.left()) / self.rect.width()), value((self.rect.bottom() - pos.y) / self.rect.height()))
    }

    /// Every value across it, a point apart.
    fn across(&self) -> impl Iterator<Item = f32> {
        let (steps, low, high) = (self.rect.width() as usize, self.low, self.high);
        (0..=steps).map(move |i| low + (high - low) * i as f32 / steps as f32)
    }

    /// What each value coming in goes out at; none for what doesn't.
    pub fn curve<O: Into<Option<f32>>>(&self, stroke: Stroke, out: impl Fn(f32) -> O) {
        // No further under the graph than it is high.
        let least = 2.0 * self.low - self.high;
        self.painter.add(Shape::line(self.across().filter_map(|v| Some(self.at(v, out(v).into()?.max(least)))).collect(), stroke));
    }

    /// From the least to the most each value coming in goes out at.
    pub fn band(&self, color: Color32, out: impl Fn(f32) -> Option<[f32; 2]>) {
        let (least, most): (Vec<Pos2>, Vec<Pos2>) = self.across().filter_map(|v| out(v).map(|ends| (self.at(v, ends[0]), self.at(v, ends[1])))).unzip();
        area(&self.painter, &least, Until::Line(&most), color);
    }

    /// Where what comes in is now.
    pub fn now(&self, input: f32, output: f32) {
        self.painter.circle_filled(self.at(input.clamp(self.low, self.high), output.clamp(self.low, self.high)), 3.5, theme::text());
    }

    /// The `line`th line of what it says at its top.
    pub fn reading(&self, line: usize, text: String) {
        self.painter.text(self.rect.left_top() + vec2(6.0, 4.0 + 14.0 * line as f32), Align2::LEFT_TOP, text, FontId::monospace(10.0), theme::text_dim());
    }
}
