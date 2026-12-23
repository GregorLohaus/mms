//! The Humanize's editor: how notes spread in time and velocity, how they wander over the bars where
//! the song is, and which of them don't play, all as the device draws them there; under it a keyboard
//! with the keys down and what they sound.

use eframe::egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::piano::{Mark, Piano, Shown};
use super::piano_roll::note_name;
use super::synth_editor::{choice, knobs, value};
use super::theme;
use super::widgets::Table;
use crate::audio::dsp::NoteOn;
use crate::audio::humanize::{Chord, Settings};
use crate::model::{NOTE_NAMES, Track, Uid, beats_to_seconds, humanize as h};
use crate::session::Session;

const WIDTH: f32 = 720.0;
const SIDE_W: f32 = 264.0;
/// How wide the chance of each velocity is drawn, beside the spread.
const CHANCE_W: f32 = 34.0;
const SONG_H: f32 = 120.0;
/// How many octaves the keyboard has.
const OCTAVES: u8 = 5;
/// The notes drawn: a run of 16ths over so many beats, those the playhead is in, the beat harder
/// than what is between.
const BEATS: usize = 8;
const VELOCITIES: [f32; 4] = [0.9, 0.5, 0.75, 0.5];
/// How many such stretches of the song the spread shows.
const STRETCHES: usize = 4;

/// One of the notes drawn: where it falls, and what the device makes of it, how many milliseconds
/// late and how hard; where it isn't played, what it would have been.
struct Drawn {
    beat: f64,
    late: f32,
    velocity: f32,
    plays: bool,
}

/// What `values` make of the run of 16ths for `beats` from `from`.
fn drawn(values: &[f32], tempo: f64, from: f64, beats: usize) -> Vec<Drawn> {
    let (settings, all) = (Settings::new(values, tempo), {
        let mut sure = values.to_vec();
        (sure[h::CHANCE], sure[h::BY_VELOCITY]) = (100.0, 0.0);
        Settings::new(&sure, tempo)
    });
    (0..beats * 4)
        .filter_map(|k| {
            let beat = from + k as f64 / 4.0;
            let note = NoteOn { beat, end: beat + 0.25, ..NoteOn::held(60, VELOCITIES[k % 4]) };
            let made = |s: &Settings| s.made(&note, note.velocity as f64, |b| b, 0, &mut Chord::default());
            let plays = made(&settings).is_some();
            made(&all).map(|n| Drawn { beat, late: (beats_to_seconds(n.beat - beat, tempo) * 1000.0) as f32, velocity: n.velocity, plays })
        })
        .collect()
}

/// The milliseconds either side of the beat a picture goes to: the least of a few that hold all.
fn reach(values: &[f32]) -> f32 {
    let most = values[h::TIMING] + values[h::LEAN].abs();
    [10.0, 20.0, 40.0].into_iter().find(|r| most <= *r).unwrap_or(100.0)
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, tempo: f64) {
    table.set_width(WIDTH);
    let playhead = session.transport.playhead;
    let values: Vec<f32> = (0..=h::SEED).map(|i| value(track, device, i, playhead)).collect();
    let color = theme::accent();
    let from = (playhead / BEATS as f64).floor() * BEATS as f64;
    let notes = drawn(&values, tempo, from, BEATS * STRETCHES);
    table.blocks(2, |row| {
        row.block_of(SIDE_W, |table| {
            table.title("Spread", "early or late, soft to hard, and chance");
            spread(table, &values, tempo, &notes, color);
        });
        row.block(|table| {
            table.title("Over the Song", "a run of 16ths here, early to late");
            song(table, &values, tempo, &notes[..BEATS * 4], (from, playhead), color);
            knobs(table, track, device, session, color, &[(h::TIMING, "Timing"), (h::LEAN, "Lean"), (h::DRIFT, "Drift"), (h::VELOCITY, "Velocity"), (h::LENGTH, "Length")]);
            knobs(table, track, device, session, color, &[(h::CHANCE, "Chance"), (h::BY_VELOCITY, "By Velocity"), (h::OCTAVES, "Octaves"), (h::STEPS, "Steps"), (h::SEED, "Seed")]);
        });
    });
    for (index, name, labels) in [(h::DIRECTION, "Jumps", &h::DIRECTIONS[..]), (h::CHORDS, "Chords", &h::CHORD_CHOICES), (h::PASSES, "Loop Passes", &h::PASS_CHOICES)] {
        table.row(name, |ui| {
            if choice(ui, track, device, index, labels, color) {
                session.action_label = Some(format!("Humanize {name}"));
            }
        });
    }
    keys(table, device, session, color);
}

/// The keys down, those of a clip too, and what they sound: another octave or step, or nothing.
fn keys(table: &mut Table<'_>, device: Uid, session: &mut Session, color: Color32) {
    let mut shown = Shown::new(table, device, session);
    let Shown { key, down, sounding } = shown;
    let on = |keys: u128| (0..128u8).filter(move |p| keys & 1 << p != 0);
    let names = |keys: u128| on(keys).map(note_name).collect::<Vec<_>>().join(" ");
    table.title("Keys", &match (down, sounding) {
        (0, 0) => "those down, and what they sound".into(),
        (_, 0) => format!("{} down", names(down)),
        (0, _) => format!("{} sounding", names(sounding)),
        _ => format!("{} down, {} sounding", names(down), names(sounding)),
    });
    let piano = Piano::new(table, "Keys", OCTAVES, on(down | sounding).chain([key]));
    piano.paint(0, |pitch| {
        let color = match (sounding & 1 << pitch != 0, down & 1 << pitch != 0) {
            (true, _) => color,
            (_, true) => theme::clip_loop().gamma_multiply(0.5),
            _ => return None,
        };
        Some(Mark { color, label: NOTE_NAMES[pitch as usize % 12].into() })
    });
    piano.play(table, device, session, &mut shown);
    piano.response.on_hover_text("Click a key to hear what becomes of it: played live it can come late, not early");
}

fn dot(painter: &eframe::egui::Painter, at: Pos2, note: &Drawn, color: Color32) {
    let size = 1.5 + 2.0 * note.velocity;
    if note.plays {
        painter.circle_filled(at, size, color.gamma_multiply(0.85));
    } else {
        painter.circle_stroke(at, size, Stroke::new(1.0_f32, theme::text_dim()));
    }
}

/// Every note by how late it comes, across, and how hard, up; at the end how likely one of each
/// velocity is to play.
fn spread(table: &mut Table<'_>, values: &[f32], tempo: f64, notes: &[Drawn], color: Color32) {
    let (painter, response) = table.graph("Spread", table.width(), Sense::hover());
    let whole = response.rect;
    let rect = Rect::from_min_max(whole.min, pos2(whole.right() - CHANCE_W, whole.bottom()));
    let chances = Rect::from_min_max(pos2(rect.right(), whole.top()), whole.max);
    let reach = reach(values);
    let x = |ms: f32| rect.center().x + ms / reach * (rect.width() * 0.5 - 6.0);
    let y = |velocity: f32| rect.bottom() - 8.0 - velocity * (rect.height() - 16.0);
    let (timing, lean) = (values[h::TIMING], values[h::LEAN]);
    painter.rect_filled(Rect::from_x_y_ranges(x(lean - timing)..=x(lean + timing), rect.y_range()), 0.0, color.gamma_multiply(0.10));
    for ms in [-reach, -reach * 0.5, reach * 0.5, reach] {
        painter.vline(x(ms), rect.y_range(), Stroke::new(1.0_f32, theme::grid_sub()));
    }
    for v in VELOCITIES[..3].iter() {
        painter.hline(rect.x_range(), y(*v), Stroke::new(1.0_f32, theme::grid_sub()));
    }
    painter.vline(x(0.0), rect.y_range(), Stroke::new(1.0_f32, theme::grid_beat()));
    for note in notes {
        dot(&painter, pos2(x(note.late), y(note.velocity)), note, color);
    }
    let dim = |at: Pos2, align: Align2, text: String| painter.text(at, align, text, FontId::monospace(10.0), theme::text_dim());
    dim(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, format!("{reach:.0} ms early"));
    dim(rect.right_top() + vec2(-6.0, 4.0), Align2::RIGHT_TOP, "late".into());

    painter.vline(chances.left(), whole.y_range(), Stroke::new(1.0_f32, theme::separator()));
    let settings = Settings::new(values, tempo);
    let inner = chances.shrink2(vec2(4.0, 0.0));
    // Bent only where it reaches all or none, so what is left of it is convex.
    let likely = (0..=40).map(|k| k as f32 / 40.0).map(|v| (v, settings.likely(v as f64) as f32)).filter(|(_, share)| *share > 0.0);
    let mut area: Vec<Pos2> = likely.map(|(v, share)| pos2(inner.left() + share * inner.width(), y(v))).collect();
    if let (Some(first), Some(last)) = (area.first().copied(), area.last().copied()) {
        area.extend([pos2(inner.left(), last.y), pos2(inner.left(), first.y)]);
        painter.add(Shape::convex_polygon(area, color.gamma_multiply(0.35), Stroke::NONE));
    }
    let left_out = notes.iter().filter(|n| !n.plays).count();
    if left_out > 0 {
        dim(rect.left_bottom() + vec2(6.0, -4.0), Align2::LEFT_BOTTOM, format!("{}% left out", (left_out * 100 + notes.len() / 2) / notes.len()));
    }
}

/// The notes where the song is, each over or under the beat by how early or late it comes, along the
/// line they wander by.
fn song(table: &mut Table<'_>, values: &[f32], tempo: f64, notes: &[Drawn], (from, playhead): (f64, f64), color: Color32) {
    let (painter, response) = table.graph("Over the Song", SONG_H, Sense::hover());
    let rect = response.rect.shrink2(vec2(10.0, 8.0));
    let reach = reach(values);
    let x = |beat: f64| rect.left() + ((beat - from) / BEATS as f64) as f32 * rect.width();
    let y = |ms: f32| rect.center().y - ms / reach * rect.height() * 0.5;
    for beat in 0..=BEATS {
        let line = if beat % 4 == 0 { theme::grid_beat() } else { theme::grid_sub() };
        painter.vline(x(from + beat as f64), response.rect.y_range(), Stroke::new(1.0_f32, line));
    }
    painter.hline(rect.x_range(), y(0.0), Stroke::new(1.0_f32, theme::grid_beat()));
    let settings = Settings::new(values, tempo);
    let ms = |beats: f64| (beats_to_seconds(beats, tempo) * 1000.0) as f32;
    let line: Vec<Pos2> = (0..=BEATS * 16).map(|k| from + k as f64 / 16.0).map(|b| pos2(x(b), y(ms(settings.drifts(b))))).collect();
    painter.add(Shape::line(line, Stroke::new(1.5_f32, color.gamma_multiply(0.5))));
    for note in notes {
        let at = pos2(x(note.beat), y(note.late));
        painter.line_segment([pos2(at.x, y(0.0)), at], Stroke::new(1.0_f32, theme::grid_beat()));
        dot(&painter, at, note, color);
    }
    painter.vline(x(playhead), response.rect.y_range(), Stroke::new(1.0_f32, theme::playhead()));
    let dim = |at: Pos2, align: Align2, text: &str| painter.text(at, align, text, FontId::monospace(10.0), theme::text_dim());
    dim(response.rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, "late");
    dim(response.rect.left_bottom() + vec2(6.0, -4.0), Align2::LEFT_BOTTOM, "early");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Device;

    #[test]
    fn the_picture_is_of_what_the_device_plays() {
        let mut values: Vec<f32> = Device::create("Humanize", Uid(1)).unwrap().params.iter().map(|p| p.denormalize(p.value)).collect();
        (values[h::TIMING], values[h::LEAN], values[h::VELOCITY], values[h::CHANCE]) = (20.0, -10.0, 20.0, 60.0);
        let notes = drawn(&values, 97.0, 16.0, 64);
        assert_eq!(notes.len(), 256, "those left out too");
        let out = notes.iter().filter(|n| !n.plays).count();
        assert!((75..130).contains(&out), "{out} of 256 left out");
        for (k, n) in notes.iter().enumerate() {
            assert!((-30.0..=10.0).contains(&n.late) && (n.velocity - VELOCITIES[k % 4]).abs() <= 0.2 + 1e-6);
            assert!(n.late.abs() <= reach(&values));
        }
        assert_eq!(notes[0].beat, 16.0);
    }
}
