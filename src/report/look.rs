//! One frame of the window, kept for a report: a picture of it, the windows, panels and controls on
//! it, and what of the project showed where.

use std::sync::Arc;

use eframe::egui::{Color32, ColorImage, Order, Pos2, Rect};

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
    /// With the picture of it, where what isn't for reports is painted over.
    pub fn pictured(mut self, picture: Option<Arc<ColorImage>>) -> Self {
        self.picture = picture;
        for hidden in std::mem::take(&mut self.screen.hidden) {
            let Some(([left, top], [right, bottom])) = self.pixels(hidden) else { continue };
            let Some(picture) = self.picture.as_mut().map(Arc::make_mut) else { continue };
            for y in top..bottom {
                let row = y * picture.size[0];
                picture.pixels[row + left..row + right].fill(Color32::GRAY);
            }
        }
        self
    }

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
        let ([left, top], [right, bottom]) = self.pixels(area)?;
        Some(self.picture.as_ref()?.region_by_pixels([left, top], [right - left, bottom - top]))
    }

    /// The corners of `area` in its picture, if any of that is in there.
    fn pixels(&self, area: Rect) -> Option<([usize; 2], [usize; 2])> {
        let window = self.screen.rect();
        let [width, height] = self.picture.as_ref()?.size;
        let scale = width as f32 / window.width();
        let pixel = |at: f32, most: usize| ((at * scale).round().max(0.0) as usize).min(most);
        let (left, right) = (pixel(area.left() - window.left(), width), pixel(area.right() - window.left(), width));
        let (top, bottom) = (pixel(area.top() - window.top(), height), pixel(area.bottom() - window.top(), height));
        (left < right && top < bottom).then_some(([left, top], [right, bottom]))
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{CentralPanel, Context, Frame, RawInput, pos2, vec2};

    use super::super::screen;
    use super::*;
    use crate::ui::widgets;

    #[test]
    fn what_lets_others_in_is_in_neither_words_nor_picture() {
        let window = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 100.0));
        let (ctx, mut read, mut hidden) = (Context::default(), None, Rect::NOTHING);
        screen::ask(&ctx);
        let _ = ctx.run(RawInput { screen_rect: Some(window), ..Default::default() }, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                widgets::table(ui, |table| {
                    table.text("Project", "Song");
                    let password = table.text("Password", "hunter2");
                    screen::hide(&password);
                    hidden = password.rect;
                })
            });
            read = Screen::read(ctx);
        });
        // Two pixels to the point.
        let picture = Arc::new(ColorImage::filled([800, 200], Color32::WHITE));
        let look = Look { screen: read.unwrap(), shown: Vec::new(), picture: None }.pictured(Some(picture.clone()));
        let words = look.area(window, &Project::empty());
        assert!(words.contains("Song") && words.contains("Password") && !words.contains("hunter2"), "{words}");
        let at = |at: Pos2| look.picture.as_ref().unwrap()[((at.x * 2.0) as usize, (at.y * 2.0) as usize)];
        assert!(hidden.is_positive());
        assert_eq!([hidden.left_top(), hidden.center(), hidden.right_bottom()].map(at), [Color32::GRAY; 3]);
        assert_eq!([pos2(hidden.left(), hidden.top() - 4.0), pos2(390.0, 90.0)].map(at), [Color32::WHITE; 2]);
        assert!(look.cut(hidden).unwrap().pixels.iter().all(|p| *p == Color32::GRAY), "nor in a part of it");
        assert!(picture.pixels.iter().all(|p| *p == Color32::WHITE), "whoever else has the picture has it whole");
    }
}
