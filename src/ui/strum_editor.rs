//! The Strum's editor: its strings over time, each ringing from where the hand gets to it.

use std::collections::VecDeque;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::devices::param_row;
use super::piano_roll::note_name;
use super::synth_editor::{choice, combo, knobs, value};
use super::theme;
use super::widgets::Table;
use crate::audio::dsp::SLICE;
use crate::audio::{PROBE_HISTORY, Probe};
use crate::model::fretboard::{self, STRINGS};
use crate::model::note_ops::Direction;
use crate::model::strum::{self as s, Hand};
use crate::model::{ParamTarget, Track, Uid, seconds_to_beats};
use crate::session::Session;

const WIDTH: f32 = 720.0;
const PLOT_H: f32 = 190.0;
/// The room left of the strings for what they are, and under them for the time.
const NAMES_W: f32 = 84.0;
const SCALE_H: f32 = 18.0;
/// The chord shown before one has been played.
const SHOWN: [u8; 3] = [60, 64, 67];

/// The chord last played: its notes from the lowest up, and whether the hand came down over it.
#[derive(Clone, PartialEq, Debug)]
struct Last {
    chord: Vec<u8>,
    turned: bool,
}

/// The pitches of the bits in `set`, from the lowest up.
fn pitches(set: u128) -> Vec<u8> {
    (0..128).filter(|p| set & 1 << p != 0).collect()
}

/// What lately went through the device: the keys down and the pitches sounding, block by block.
struct Heard<'a> {
    blocks: &'a VecDeque<Probe>,
    /// How long a block is, and how long ago the last of them was, in ms.
    block: f64,
    ago: f64,
}

impl Heard<'_> {
    /// Where each pitch started to sound, from the last back.
    fn starts(&self) -> impl Iterator<Item = (usize, u8)> {
        let before = |i: usize| match i.checked_sub(1) {
            Some(i) => self.blocks[i].notes[1],
            // With all the room taken, what sounds in the first of them started before it.
            None if self.blocks.len() < PROBE_HISTORY => 0,
            None => self.blocks[0].notes[1],
        };
        (0..self.blocks.len()).rev().flat_map(move |i| pitches(self.blocks[i].notes[1] & !before(i)).into_iter().map(move |p| (i, p)))
    }

    /// The last chord, over which the hand takes `time` ms, and whose notes come `within` ms; `was`
    /// is the one before.
    fn last(&self, time: f64, within: f64, was: &Last) -> Option<Last> {
        let newest = self.starts().next()?.0;
        let blocks = |ms: f64| (ms / self.block).ceil() as usize + 1;
        let strum: Vec<(usize, u8)> = self.starts().take_while(|(i, _)| i + blocks(time) >= newest).collect();
        let (first, last) = (strum.last()?, strum.first()?);
        let keys = self.blocks.range(first.0..(newest + blocks(within)).min(self.blocks.len())).fold(0, |keys, p| keys | p.notes[0]);
        Some(Last { chord: pitches(keys), turned: if first.0 == last.0 { was.turned } else { first.1 > last.1 } })
    }

    /// How brightly `pitch` still rings since it was last struck, from 0 to 1.
    fn rings(&self, pitch: u8) -> f32 {
        let since = |i: usize| (self.blocks.len() - 1 - i) as f64 * self.block + self.ago;
        let sounding = self.blocks.iter().rposition(|p| p.notes[1] & 1 << pitch != 0);
        let Some(end) = sounding else { return 0.0 };
        let start = self.starts().find(|s| s.1 == pitch).map_or(0, |s| s.0);
        // Dying away, and damped once it is let go.
        (-(since(start) + 4.0 * since(end)) / 600.0).exp() as f32
    }
}

/// The step of a scale over `span` ms with room for `most` marks.
fn step(span: f64, most: f64) -> f64 {
    let rough = (span / most).max(1e-3);
    let ten = 10f64.powf(rough.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * ten).find(|s| *s >= rough).unwrap_or(10.0 * ten)
}

/// The strings of `hand` over time: thin until the hand gets to them, then ringing, as loud as they
/// are struck; the way it takes across them, and the beat.
fn strings(painter: &egui::Painter, rect: Rect, hand: &Hand, last: &Last, rings: impl Fn(u8) -> f32, tempo: f64, color: Color32) {
    let mut strokes = Vec::new();
    hand.strokes(&last.chord, last.turned, || 0.5, &mut strokes);
    let count = if hand.tuning.is_some() { STRINGS } else { strokes.iter().map(|s| s.string).max().map_or(1, |m| m + 1) };
    let ms = |beats: f64| crate::model::beats_to_seconds(beats, tempo) * 1000.0;
    let whole = strokes.iter().map(|s| ms(s.after)).fold(0.0, f64::max);
    // Where the first is struck, from the beat.
    let from = if hand.ends_on_beat { -whole } else { 0.0 };
    let span = whole.max(10.0);
    let plot = Rect::from_min_max(rect.min + vec2(NAMES_W, 6.0), rect.max - vec2(8.0, SCALE_H));
    let x = |ms: f64| egui::remap(ms, from - 0.12 * span..=from + 1.45 * span, plot.left() as f64..=plot.right() as f64) as f32;
    let height = plot.height() / count as f32;
    let y = |string: f32| plot.bottom() - (string + 0.5) * height;

    let every = step(1.57 * span, 9.0);
    let first = ((from - 0.12 * span) / every).ceil() as i64;
    for mark in (first..).map(|k| k as f64 * every).take_while(|m| x(*m) < plot.right() - 14.0) {
        let beat = mark == 0.0;
        painter.line_segment([pos2(x(mark), rect.top()), pos2(x(mark), plot.bottom())], Stroke::new(if beat { 1.5_f32 } else { 1.0 }, if beat { theme::grid_bar() } else { theme::grid_sub() }));
        let text = if beat { "beat".to_string() } else { format!("{mark:+} ms") };
        painter.text(pos2(x(mark), rect.bottom() - 4.0), Align2::CENTER_BOTTOM, text, FontId::monospace(9.5), theme::text_dim());
    }

    let frets = hand.tuning.filter(|_| strokes.len() > 1).map(|open| (open, fretboard::grip(&last.chord, &open, hand.position)));
    for string in 0..count {
        let (at, stroke) = (y(string as f32), strokes.iter().find(|s| s.string == string));
        // Wound strings below, thin ones above.
        let thick = egui::remap(string as f32, 0.0..=(count - 1).max(1) as f32, 1.8..=1.0);
        let dim = Stroke::new(thick * 0.6, theme::text_dim().gamma_multiply(0.5));
        let name = match (&frets, hand.tuning) {
            (Some((open, frets)), _) => (note_name(open[string]), frets[string].map_or("×".to_string(), |f| f.to_string())),
            (None, Some(open)) if stroke.is_none() => (note_name(open[string]), "×".to_string()),
            _ => (stroke.map_or(String::new(), |s| note_name(s.pitch)), String::new()),
        };
        painter.text(pos2(rect.left() + 10.0, at), Align2::LEFT_CENTER, name.0, FontId::monospace(10.5), if stroke.is_some() { theme::text() } else { theme::text_dim() });
        painter.text(pos2(rect.left() + NAMES_W - 26.0, at), Align2::CENTER_CENTER, name.1, FontId::monospace(10.5), if stroke.is_some() { color } else { theme::text_dim() });
        let Some(stroke) = stroke else {
            painter.line_segment([pos2(plot.left(), at), pos2(plot.right(), at)], dim);
            continue;
        };
        let struck = x(from + ms(stroke.after));
        painter.line_segment([pos2(plot.left(), at), pos2(struck, at)], dim);
        let rings = rings(stroke.pitch);
        let swing = (height * 0.42).min(13.0) * stroke.level as f32;
        let (long, fades) = (egui::remap(string as f32, 0.0..=(count - 1).max(1) as f32, 26.0..=13.0), plot.width() * 0.3);
        let ring: Vec<Pos2> = (0..=((plot.right() - struck) / 1.5) as usize)
            .map(|k| {
                let d = k as f32 * 1.5;
                pos2(struck + d, at - swing * (-d / fades).exp() * (d / long * std::f32::consts::TAU).sin())
            })
            .collect();
        painter.add(Shape::line(ring, Stroke::new(thick, color.gamma_multiply(0.35 + 0.35 * stroke.level as f32 + 0.3 * rings))));
        painter.circle_filled(pos2(struck, at), 2.5 + 2.0 * stroke.level as f32 + 2.0 * rings, if rings > 0.02 { theme::text() } else { color });
    }

    // The hand's way over them, all along it.
    if hand.direction != Direction::Random && strokes.len() > 1 {
        let ends = (strokes[0].string as f32, strokes[strokes.len() - 1].string as f32);
        let way: Vec<Pos2> = (0..=48)
            .map(|k| {
                let string = ends.0 + (ends.1 - ends.0) * k as f32 / 48.0;
                pos2(x(from + ms(hand.reaches(string as f64, ends.0 as f64, count))), y(string))
            })
            .collect();
        painter.add(Shape::line(way, Stroke::new(1.2_f32, theme::text_dim())));
    }
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, tempo: f64) {
    table.set_width(WIDTH);
    let (color, playhead) = (theme::accent(), session.transport.playhead);
    let values: Vec<f32> = (0..=s::POSITION).map(|i| value(track, device, i, playhead)).collect();
    let hand = Hand::new(&values, tempo);
    let ms = seconds_to_beats(0.001, tempo);
    let ago = session.probes_heard.get(&device).map_or(f64::INFINITY, |at| at.elapsed().as_secs_f64() * 1000.0);
    let heard = session.probes.get(&device).filter(|blocks| !blocks.is_empty()).map(|blocks| Heard { blocks, block: SLICE as f64 / session.tap_rate as f64 * 1000.0, ago });
    // The one last played stays when nothing plays.
    let kept = egui::Id::new(("strum_chord", device));
    let was = table.ui().data(|d| d.get_temp(kept)).unwrap_or(Last { chord: SHOWN.to_vec(), turned: false });
    let last = heard.as_ref().and_then(|h| h.last(hand.time / ms, hand.within / ms, &was)).filter(|l| !l.chord.is_empty()).unwrap_or(was);
    table.ui().data_mut(|d| d.insert_temp(kept, last.clone()));
    let rings = |pitch: u8| heard.as_ref().map_or(0.0, |h| h.rings(pitch));
    let detail = format!("{:.0} ms over {}, the {} note on the beat", hand.time / ms, if hand.tuning.is_some() { "six strings" } else { "the chord" }, if hand.ends_on_beat { "last" } else { "first" });
    table.title("Strings", &detail);
    let (painter, response) = table.graph("Strings", PLOT_H, Sense::hover());
    strings(&painter, response.rect, &hand, &last, rings, tempo, color);
    if ago < 3000.0 {
        table.ui().ctx().request_repaint();
    }

    table.blocks(2, |row| {
        row.block(|table| {
            table.row("Strings", |ui| combo(ui, track, device, s::TUNING));
        });
        row.block(|table| {
            if hand.tuning.is_some() {
                param_row(table, track, ParamTarget::Device { device, param: s::POSITION }, color, session);
            } else {
                table.note("A guitar's tuning lays the chord over its six strings");
            }
        });
    });
    table.blocks(2, |row| {
        row.block(|table| {
            table.heading_with("Direction", |ui| choice(ui, track, device, s::DIRECTION, &Direction::ALL.map(Direction::strum_label), color));
            let by_turns = hand.direction == Direction::UpDown;
            if by_turns {
                table.row("Turns Every", |ui| combo(ui, track, device, s::TURNS));
            }
            table.row("On the Beat", |ui| choice(ui, track, device, s::BEAT, &s::BEATS, color));
            table.row("Release", |ui| choice(ui, track, device, s::RELEASE, &s::RELEASES, color));
            table.note(if by_turns { "Up over a chord on the bar's first of these, down on the next, and so on" } else { "Up is from the lowest note to the highest" });
        });
        row.block(|table| {
            table.heading_with("Time", |ui| {
                super::widgets::caption_cell(ui, "Sync");
                choice(ui, track, device, s::SYNC, &["Off", "On"], color);
            });
            let synced = value(track, device, s::SYNC, playhead) >= 0.5;
            let mut set: Vec<(usize, &str)> = if synced { vec![(s::DIVISION, "Division"), (s::FEEL, "Feel")] } else { vec![(s::TIME, "Time")] };
            set.extend([(s::CURVE, "Curve"), (s::VELOCITY, "Velocity"), (s::WITHIN, "Within")]);
            knobs(table, track, device, session, color, &set);
            table.note("A key waits as long as Within for the others of its chord");
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_chord_is_the_one_shown_and_the_way_it_went() {
        let set = |pitches: &[u8]| pitches.iter().fold(0u128, |s, p| s | 1 << p);
        let mut blocks = VecDeque::new();
        // In blocks of a ms: a note alone; then a chord whose keys come 10 ms apart, struck from the
        // top down over 60; and the same again as it ends, the other way.
        let mut play = |ms: usize, keys: &[u8], sounding: &[u8]| blocks.extend(std::iter::repeat_n(Probe { notes: [set(keys), set(sounding)], ..Default::default() }, ms));
        play(100, &[50], &[50]);
        play(200, &[], &[]);
        play(10, &[64, 71], &[71]);
        play(20, &[64, 67, 71], &[71]);
        play(30, &[64, 67, 71], &[67, 71]);
        play(200, &[64, 67, 71], &[64, 67, 71]);
        let was = Last { chord: SHOWN.to_vec(), turned: false };
        let last = |blocks: &VecDeque<Probe>, was: &Last| Heard { blocks, block: 1.0, ago: 0.0 }.last(60.0, 30.0, was);
        let down = Last { chord: vec![64, 67, 71], turned: true };
        assert_eq!(last(&blocks, &was), Some(down.clone()));
        let rings = |blocks: &VecDeque<Probe>, pitch: u8, ago: f64| Heard { blocks, block: 1.0, ago }.rings(pitch);
        assert!(rings(&blocks, 64, 0.0) > rings(&blocks, 71, 0.0) && rings(&blocks, 71, 0.0) > 0.5, "the last struck the brightest");
        assert!(rings(&blocks, 50, 0.0) < 0.1 && rings(&blocks, 64, 1000.0) < 0.1 && rings(&blocks, 90, 0.0) == 0.0);
        let mut play = |ms: usize, sounding: &[u8]| blocks.extend(std::iter::repeat_n(Probe { notes: [set(&[64, 67, 71]), set(sounding)], ..Default::default() }, ms));
        play(30, &[64]);
        play(30, &[64, 67]);
        play(50, &[64, 67, 71]);
        assert_eq!(last(&blocks, &down), Some(Last { chord: vec![64, 67, 71], turned: false }));
        assert_eq!(last(&VecDeque::new(), &was), None);
    }

    #[test]
    fn the_scale_has_room_for_its_marks() {
        for span in [10.0, 60.0, 157.0, 700.0, 4000.0] {
            let s = step(span, 9.0);
            assert!(span / s <= 9.0 && span / s > 3.0, "{span}: {s}");
        }
    }
}
