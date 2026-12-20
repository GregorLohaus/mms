//! Picks a part of the window: it stands still as a picture of itself, and a drag takes an area of
//! it, or a click the thing under the pointer, outlined with what it is called. Escape or the other
//! button backs out.
//!
//! The mouse and the keyboard are the picker's alone meanwhile (`Picker::input` takes them out of the
//! raw input), so that a menu that was open stays open and nothing is played or deselected.

use eframe::egui::{self, Align2, Color32, CursorIcon, Event, FontId, Key, Painter, PointerButton, Pos2, Rect, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, pos2, vec2};

use super::theme;
use crate::report::look::Look;

/// How far the pointer goes with the button held for that to be a drag.
const DRAG: f32 = 4.0;

/// How far the words on what to do are from the window's edge.
const HINT: f32 = 48.0;

const BUTTONS: [PointerButton; 5] = [PointerButton::Primary, PointerButton::Secondary, PointerButton::Middle, PointerButton::Extra1, PointerButton::Extra2];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Picked {
    Area(Rect),
    /// It was backed out of.
    Nothing,
}

pub struct Picker {
    pub look: Look,
    picture: TextureHandle,
    /// Where the pointer is, and where its button went down.
    at: Option<Pos2>,
    from: Option<Pos2>,
    /// Buttons held since before: the app hears them let go.
    held: Vec<PointerButton>,
    picked: Option<Picked>,
}

impl Picker {
    /// Picks from what `look` saw, if there is a picture of it.
    pub fn new(ctx: &egui::Context, look: Look) -> Option<Self> {
        let picture = ctx.load_texture("report_window", look.picture.clone()?, TextureOptions::NEAREST);
        let (at, held) = ctx.input(|i| (i.pointer.latest_pos(), BUTTONS.into_iter().filter(|b| i.pointer.button_down(*b)).collect()));
        Some(Self { look, picture, at, from: None, held, picked: None })
    }

    /// Takes the mouse and the keyboard out of a frame's raw input, but for where the pointer is and
    /// what is let go that was held before.
    pub fn input(&mut self, events: &mut Vec<Event>) {
        events.retain(|event| match event {
            Event::PointerMoved(at) => {
                self.at = Some(*at);
                true
            }
            Event::PointerButton { button, pressed: false, .. } if self.held.contains(button) => {
                self.held.retain(|b| b != button);
                true
            }
            Event::PointerButton { pos, button: PointerButton::Primary, pressed, .. } => {
                self.at = Some(*pos);
                if *pressed {
                    self.from = Some(*pos);
                } else if let Some(area) = self.area() {
                    self.picked = Some(Picked::Area(area));
                    self.from = None;
                }
                false
            }
            Event::PointerButton { pressed, .. } => {
                if !pressed {
                    self.picked = Some(Picked::Nothing);
                }
                false
            }
            Event::Key { key, pressed: true, .. } => {
                if *key == Key::Escape {
                    self.picked = Some(Picked::Nothing);
                }
                false
            }
            Event::Text(_) | Event::Ime(_) | Event::Copy | Event::Cut | Event::Paste(_) | Event::MouseWheel { .. } | Event::Zoom(_) | Event::Rotate(_) | Event::Touch { .. } => false,
            _ => true,
        });
    }

    /// What is dragged over, if the button is held and has gone anywhere.
    fn dragged(&self) -> Option<Rect> {
        let (from, at) = (self.from?, self.at?);
        (from.distance(at) >= DRAG).then(|| Rect::from_two_pos(from, at).intersect(self.look.screen.rect())).filter(|r| r.width() >= 1.0 && r.height() >= 1.0)
    }

    /// What is taken were the button let go now.
    fn area(&self) -> Option<Rect> {
        self.from?;
        self.dragged().or_else(|| self.look.screen.named_at(self.at?).map(|n| n.0))
    }

    /// Draws the window as it was, over all else, and says what was picked once something is.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Picked> {
        let window = self.look.screen.rect();
        let painter = ctx.layer_painter(super::cursor::layer());
        let picture = |painter: &Painter, tint: Color32| painter.image(self.picture.id(), window, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), tint);
        // The window may be see-through, and so its picture.
        painter.rect_filled(painter.clip_rect(), 0.0, theme::panel_dark().to_opaque());
        picture(&painter, Color32::from_gray(120));
        let shown = match self.dragged() {
            Some(area) => Some((area, crate::report::screen::size(area))),
            None => self.at.and_then(|at| self.look.screen.named_at(at)),
        };
        if let Some((area, name)) = shown {
            picture(&painter.with_clip_rect(area), Color32::WHITE);
            painter.rect_stroke(area, 0.0, Stroke::new(1.0_f32, theme::accent()), StrokeKind::Outside);
            tag(&painter, Align2::LEFT_BOTTOM, area.left_top() - vec2(0.0, 2.0), &name, theme::accent());
        }
        // Out of the pointer's way.
        let (anchor, at) = match self.at.is_some_and(|at| at.y < window.center().y) {
            true => (Align2::CENTER_BOTTOM, window.center_bottom() - vec2(0.0, HINT)),
            false => (Align2::CENTER_TOP, window.center_top() + vec2(0.0, HINT)),
        };
        tag(&painter, anchor, at, "Drag over what to show, or click what is outlined · Esc goes back", theme::panel());
        ctx.set_cursor_icon(CursorIcon::Crosshair);
        self.picked.take()
    }
}

/// `text` on `fill`, its `anchor` at `at`, or as near to that as it fits.
fn tag(painter: &Painter, anchor: Align2, at: Pos2, text: &str, fill: Color32) {
    let room = painter.clip_rect();
    let ink = theme::contrast_text(fill);
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(11.5), ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.width() - 16.0);
    let text = painter.layout_job(job);
    let rect = anchor.anchor_size(at, text.size() + vec2(12.0, 6.0));
    let rect = rect.translate((room.min - rect.min).max(Vec2::ZERO) + (room.max - rect.max).min(Vec2::ZERO));
    painter.rect_filled(rect, 0.0, fill);
    painter.galley(Align2::CENTER_CENTER.align_size_within_rect(text.size(), rect).min, text, ink);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::report::screen::tests::{App, CARD, WINDOW};

    fn moved(x: f32, y: f32) -> Event {
        Event::PointerMoved(pos2(x, y))
    }

    fn button(button: PointerButton, pressed: bool, x: f32, y: f32) -> Event {
        Event::PointerButton { pos: pos2(x, y), button, pressed, modifiers: Default::default() }
    }

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() }
    }

    /// A picker over the test window, whose picture has two pixels to the point, each with its place.
    fn picker(ctx: &egui::Context) -> Picker {
        let size = [WINDOW.width() as usize * 2, WINDOW.height() as usize * 2];
        let pixels = (0..size[1]).flat_map(|y| (0..size[0]).map(move |x| Color32::from_rgb((x % 256) as u8, (y % 256) as u8, 0))).collect();
        let look = Look { screen: App::seen(ctx), shown: Vec::new(), picture: Some(Arc::new(egui::ColorImage::new(size, pixels))) };
        Picker::new(ctx, look).unwrap()
    }

    /// Gives it a frame's events, and says what the app gets of them and what was picked.
    fn give(ctx: &egui::Context, picker: &mut Picker, mut events: Vec<Event>) -> (Vec<Event>, Option<Picked>) {
        picker.input(&mut events);
        let mut picked = None;
        let _ = ctx.run(egui::RawInput { screen_rect: Some(WINDOW), ..Default::default() }, |ctx| picked = picker.show(ctx));
        (events, picked)
    }

    #[test]
    fn a_drag_takes_an_area_within_the_window() {
        let ctx = egui::Context::default();
        let mut picker = picker(&ctx);
        let primary = PointerButton::Primary;
        assert_eq!(give(&ctx, &mut picker, vec![moved(100.0, 50.0), button(primary, true, 100.0, 50.0)]), (vec![moved(100.0, 50.0)], None));
        assert_eq!(give(&ctx, &mut picker, vec![moved(40.0, 900.0)]).1, None);
        let (app, picked) = give(&ctx, &mut picker, vec![button(primary, false, 40.0, 900.0)]);
        let area = Rect::from_min_max(pos2(40.0, 50.0), pos2(100.0, 600.0));
        assert_eq!((app, picked), (vec![], Some(Picked::Area(area))));
        let cut = picker.look.cut(area).unwrap();
        assert_eq!((cut.size, cut.pixels[0]), ([120, 1100], Color32::from_rgb(80, 100, 0)));
        assert!(picker.look.cut(Rect::from_min_size(pos2(40.0, 50.0), vec2(0.1, 5.0))).is_none());
    }

    #[test]
    fn a_click_takes_what_is_outlined() {
        let ctx = egui::Context::default();
        let mut picker = picker(&ctx);
        let (x, y) = (CARD.right() - 10.0, CARD.bottom() - 10.0);
        give(&ctx, &mut picker, vec![button(PointerButton::Primary, true, x, y)]);
        assert_eq!(give(&ctx, &mut picker, vec![button(PointerButton::Primary, false, x, y)]).1, Some(Picked::Area(CARD)));
    }

    #[test]
    fn the_app_gets_nothing_of_it_but_the_end_of_what_was_held() {
        let ctx = egui::Context::default();
        // The right button is down as it begins.
        let _ = ctx.run(egui::RawInput { events: vec![button(PointerButton::Secondary, true, 5.0, 5.0)], ..Default::default() }, |_| {});
        let mut picker = picker(&ctx);
        assert_eq!(picker.held, [PointerButton::Secondary]);
        let let_go = [button(PointerButton::Secondary, false, 5.0, 5.0), key(Key::S, false)];
        let typed = [key(Key::S, true), Event::Text("s".into()), Event::Copy, Event::Paste("x".into()), Event::Zoom(1.1)];
        let (app, picked) = give(&ctx, &mut picker, [&let_go[..], &typed].concat());
        assert_eq!((app, picked), (let_go.to_vec(), None));
        // Escape and the other button, once it is let go, back out.
        assert_eq!(give(&ctx, &mut picker, vec![key(Key::Escape, true)]), (vec![], Some(Picked::Nothing)));
        assert_eq!(give(&ctx, &mut picker, vec![button(PointerButton::Secondary, true, 9.0, 9.0)]), (vec![], None));
        assert_eq!(give(&ctx, &mut picker, vec![button(PointerButton::Secondary, false, 9.0, 9.0)]), (vec![], Some(Picked::Nothing)));
    }
}
