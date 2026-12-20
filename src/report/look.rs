//! One frame of the window, kept for a report: a picture of it, the windows, panels and controls on
//! it, and what of the project showed where.

use std::sync::Arc;

use eframe::egui::{ColorImage, Order, Pos2, Rect};

use super::place::Words;
use super::screen::Screen;
use crate::model::Project;
use crate::ui::people::Shown;

pub struct Look {
    pub screen: Screen,
    pub shown: Vec<Shown>,
    /// It comes some frames after the rest.
    pub picture: Option<Arc<ColorImage>>,
}

impl Look {
    /// The whole window, in words.
    pub fn overview(&self, project: &Project) -> String {
        let mut out = self.screen.overview();
        if let Some(on) = self.screen.pointer().and_then(|at| self.shown_at(at)) {
            out += &format!("\nthere, of the project: {}", Words(project).spot(on));
        }
        out
    }

    /// What of the project is at `at`.
    fn shown_at(&self, at: Pos2) -> Option<crate::multiplayer::Spot> {
        let point = Rect::from_min_size(at, eframe::egui::vec2(0.01, 0.01));
        // What lies on something else comes after it, and a window's after what is behind it.
        let there = self.shown.iter().filter(|s| s.layer.order != Order::Tooltip && self.screen.in_sight(s.layer, point));
        there.filter_map(|s| s.within(point)).next_back().map(|s| s.from)
    }

    /// What is in `area` of it, in words.
    pub fn area(&self, area: Rect, project: &Project) -> String {
        let mut out = format!("{} of the window's {}", super::screen::place(area), super::screen::size(self.screen.rect()));
        let shown = Words(project).shown(&self.shown, &self.screen, area);
        for (heading, text) in [("on the screen there", self.screen.list(area)), ("of the project there", shown)] {
            if !text.is_empty() {
                out += &format!("\n{heading}:");
                text.lines().for_each(|line| out += &format!("\n  {line}"));
            }
        }
        out
    }

    /// The part of its picture that shows `area`, in the picture's own pixels.
    pub fn cut(&self, area: Rect) -> Option<ColorImage> {
        let picture = self.picture.as_ref()?;
        let window = self.screen.rect();
        let [width, height] = picture.size;
        let scale = width as f32 / window.width();
        let pixel = |at: f32, most: usize| ((at * scale).round().max(0.0) as usize).min(most);
        let (left, right) = (pixel(area.left() - window.left(), width), pixel(area.right() - window.left(), width));
        let (top, bottom) = (pixel(area.top() - window.top(), height), pixel(area.bottom() - window.top(), height));
        (left < right && top < bottom).then(|| picture.region_by_pixels([left, top], [right - left, bottom - top]))
    }
}
