//! A keyboard lying down, for a device's editor to show notes on and to be played with the mouse.

use std::ops::RangeInclusive;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Response, Sense, Stroke, pos2, vec2};

use super::piano_roll::{is_black, note_name};
use super::theme;
use super::widgets::Table;
use crate::model::Uid;
use crate::session::{Keyboard, Session};

const HEIGHT: f32 = 96.0;
/// How hard the mouse plays a key.
pub(super) const VELOCITY: f32 = 100.0 / 127.0;
/// How far down the white keys the black ones reach, and how wide they are.
const BLACK: (f32, f32) = (0.62, 0.62);

/// A keyboard across a table, its keys from one C to another.
pub struct Piano {
    painter: egui::Painter,
    pub response: Response,
    rect: Rect,
    keys: RangeInclusive<u8>,
    /// How wide a white key is; or, where each is under its place in a plot, every key.
    white: f32,
    even: bool,
}

/// How a key is marked: filled with a colour, and what it says at its foot.
pub struct Mark {
    pub color: Color32,
    pub label: String,
}

/// The keys a note effect's editor shows.
pub struct Shown {
    /// The one played, as long as it is, or the last one that was.
    pub key: u8,
    /// The keys down and the pitches they sound (a bit for each), none while nothing plays.
    pub down: u128,
    pub sounding: u128,
}

impl Shown {
    fn id(device: Uid) -> egui::Id {
        egui::Id::new(("shown_key", device))
    }

    pub fn new(table: &mut Table<'_>, device: Uid, session: &Session) -> Self {
        let [down, sounding] = session.flows.get(&device).map_or([0; 2], |f| f.sounding());
        let mut key: u8 = table.ui().data(|d| d.get_temp(Self::id(device))).unwrap_or(60);
        if down != 0 && down & 1 << key == 0 {
            key = down.trailing_zeros() as u8;
        }
        Self { key, down, sounding }
    }
}

/// How many white keys are under `pitch`, from C-2 up.
fn whites(pitch: u8) -> usize {
    pitch as usize / 12 * 7 + [0, 1, 1, 2, 2, 3, 4, 4, 5, 5, 6, 6][pitch as usize % 12]
}

/// Plays `held`, a pitch and how hard, through `device`'s track for as long as it is asked for, as a
/// key of the keyboard live notes come from.
pub fn sound(table: &mut Table<'_>, device: Uid, session: &mut Session, held: Option<(u8, f32)>) {
    let device = Keyboard::Device(device);
    let playing = held.map(|(pitch, velocity)| (device, pitch, velocity));
    if playing != session.key_play.filter(|(d, ..)| *d == device) {
        session.key_play = playing;
        table.ui().ctx().request_repaint();
    }
}

impl Piano {
    /// Called `name`, `octaves` wide around `shown` (the pitches it has to show): from C1, or whole
    /// octaves from there as far as takes them in.
    pub fn new(table: &mut Table<'_>, name: &str, octaves: u8, shown: impl Iterator<Item = u8> + Clone) -> Self {
        let (painter, response) = table.graph(name, HEIGHT, Sense::click_and_drag());
        let (low, high) = (shown.clone().min().unwrap_or(60), shown.max().unwrap_or(60));
        let mut from = 36u8;
        while from + 12 * octaves < high && from + 12 * octaves < 120 {
            from += 12;
        }
        while from > low && from > 0 {
            from -= 12;
        }
        let keys = from..=(from + 12 * octaves).min(127);
        let rect = response.rect.shrink(1.0);
        let white = rect.width() / (whites(*keys.end()) - whites(from) + 1) as f32;
        Self { painter, response, rect, keys, white, even: false }
    }

    /// All the keys in `rect` of a graph, each as wide as the others: under a plot that has them
    /// across.
    pub fn under(painter: &egui::Painter, response: &Response, rect: Rect) -> Self {
        Self { painter: painter.clone(), response: response.clone(), rect, keys: 0..=127, white: rect.width() / 128.0, even: true }
    }

    fn key(&self, pitch: u8) -> Rect {
        if self.even {
            let own = Rect::from_min_size(pos2(self.rect.left() + pitch as f32 * self.white, self.rect.top()), vec2(self.white, self.rect.height()));
            if is_black(pitch) {
                return Rect { max: pos2(own.right(), own.top() + own.height() * BLACK.0), ..own };
            }
            // Up to the middle of the black ones beside it, under them.
            let under = |black: bool| if black { self.white * 0.5 } else { 0.0 };
            return Rect { min: pos2(own.left() - under(pitch > 0 && is_black(pitch - 1)), own.top()), max: pos2(own.right() + under(is_black(pitch + 1)), own.bottom()) };
        }
        let left = self.rect.left() + (whites(pitch) - whites(*self.keys.start())) as f32 * self.white;
        if is_black(pitch) {
            let width = self.white * BLACK.1;
            return Rect::from_min_size(pos2(left - width * 0.5, self.rect.top()), vec2(width, self.rect.height() * BLACK.0));
        }
        Rect::from_min_size(pos2(left, self.rect.top()), vec2(self.white, self.rect.height()))
    }

    fn at(&self, pos: Pos2) -> Option<u8> {
        let under = |black: bool| self.keys.clone().find(|p| is_black(*p) == black && self.key(*p).contains(pos));
        under(true).or_else(|| under(false))
    }

    /// Plays the key the mouse holds down through the device's track, as one of the keyboard live
    /// notes come from, and has it shown.
    pub fn play(&self, table: &mut Table<'_>, device: Uid, session: &mut Session, shown: &mut Shown) {
        let held = self.held();
        if let Some(pitch) = held {
            shown.key = pitch;
        }
        sound(table, device, session, held.map(|pitch| (pitch, VELOCITY)));
        table.ui().data_mut(|d| d.insert_temp(Shown::id(device), shown.key));
    }

    /// The key the mouse holds down.
    fn held(&self) -> Option<u8> {
        self.response.is_pointer_button_down_on().then(|| self.response.interact_pointer_pos()).flatten().and_then(|pos| self.at(pos))
    }

    /// Paints the keys as `mark` has them, those of `scale` (a bit for each of the twelve, 0 for none)
    /// with a line at their foot.
    pub fn paint(&self, scale: u16, mark: impl Fn(u8) -> Option<Mark>) {
        // As a piano roll's keys are, in any theme.
        let (ivory, ebony) = (Color32::from_gray(200), Color32::from_gray(26));
        // Over the keys beside, where one is too narrow for what it says.
        let mut labels = Vec::new();
        for black in [false, true] {
            for pitch in self.keys.clone().filter(|p| is_black(*p) == black) {
                let key = self.key(pitch);
                let mark = mark(pitch);
                let own = if black { ebony } else { ivory };
                let color = mark.as_ref().map_or(own, |m| own.lerp_to_gamma(m.color.to_opaque(), m.color.a() as f32 / 255.0));
                self.painter.rect_filled(key.shrink2(vec2(0.5, 0.0)), 0.0, color);
                if black {
                    self.painter.rect_stroke(key.shrink2(vec2(0.5, 0.0)), 0.0, Stroke::new(1.0_f32, ebony), egui::StrokeKind::Inside);
                }
                if scale & 1 << (pitch % 12) != 0 {
                    let line = Rect::from_min_max(pos2(key.left() + 2.0, key.bottom() - 3.0), pos2(key.right() - 2.0, key.bottom() - 1.0));
                    self.painter.rect_filled(line, 0.0, theme::accent());
                }
                let label = mark.map(|m| m.label).or_else(|| (pitch % 12 == 0).then(|| note_name(pitch)));
                if let Some(label) = label {
                    labels.push((pos2(key.center().x, key.bottom() - if self.even { 0.0 } else { 5.0 }), label, theme::contrast_text(color)));
                }
            }
        }
        for (at, label, color) in labels {
            self.painter.text(at, Align2::CENTER_BOTTOM, label, FontId::proportional(9.0), color);
        }
    }
}
