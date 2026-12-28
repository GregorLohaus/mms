//! The Organ's editor: its nine drawbars in their colours, its rotary speaker turning beside them, then
//! a card each for the percussion and the vibrato, the keys, the amplifier and the speaker.

use eframe::egui::{Color32, Rect, Sense, pos2};

use super::devices::param_drawbar;
use super::rotary_editor::{self, KNOBS, PICTURE_H, picture};
use super::synth_editor::{choice, knobs, mpe, value};
use super::theme;
use super::widgets::Table;
use crate::model::{ParamTarget, Track, Uid, organ as o, rotary as r};
use crate::session::Session;

/// Four cards across, each four knobs wide and sharing its lines with the next; the drawbars over three.
const CARD_W: f32 = 254.0;
const WIDTH: f32 = 4.0 * CARD_W - 3.0;
const BARS_W: f32 = 3.0 * CARD_W - 2.0;

/// The colour of drawbar `bar`: brown for the two that sound below the key's own pitch or lean on them,
/// white for the octaves, black for what lies between.
fn bar_color(bar: usize) -> Color32 {
    match bar {
        0 | 1 => Color32::from_rgb(126, 76, 48),
        4 | 6 | 7 => Color32::from_rgb(64, 66, 72),
        _ => Color32::from_rgb(232, 229, 218),
    }
}

fn drawbars(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    let playhead = session.transport.playhead;
    let bars: [f32; o::BARS] = std::array::from_fn(|bar| value(track, device, o::BAR + bar, playhead));
    let struck = value(track, device, o::PERCUSSION, playhead).round() > 0.0;
    table.title("Drawbars", &format!("{} · further out is louder", o::registration(&bars)));
    let (_, graph) = table.graph("Drawbars", PICTURE_H, Sense::hover());
    let rect = graph.rect.shrink(6.0);
    let width = rect.width() / o::BARS as f32;
    let ui = table.ui();
    for bar in 0..o::BARS {
        let place = Rect::from_x_y_ranges(rect.left() + width * bar as f32 + 5.0..=rect.left() + width * (bar + 1) as f32 - 5.0, rect.y_range());
        // The percussion has its contacts.
        let silent = struck && bar == o::TAKEN;
        let color = if silent { bar_color(bar).gamma_multiply(0.35) } else { bar_color(bar) };
        param_drawbar(ui, place, track, ParamTarget::Device { device, param: o::BAR + bar }, color, session, o::FEET[bar]);
        if silent {
            ui.painter().line_segment([pos2(place.left(), place.top() + 9.0), pos2(place.right(), place.top() + 9.0)], (1.0, theme::text_dim()));
        }
    }
}

pub fn body(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session) {
    table.set_width(WIDTH);
    let rotors = rotary_editor::colors();
    // Straight from the amplifier, nothing of the speaker is heard.
    let direct = value(track, device, o::SPEAKER, session.transport.playhead) < 0.5;
    table.blocks(2, |row| {
        row.block_of(BARS_W, |table| drawbars(table, track, device, session));
        row.block(|table| {
            table.title("Speaker", if direct { "not heard at Direct" } else { "from above; drag a mic" });
            if direct {
                table.ui().disable();
            }
            picture(table, track, device, o::ROTARY, session, rotors);
        });
    });
    table.blocks(4, |row| {
        let strike = theme::clip_loop();
        row.block(|table| {
            table.heading("Percussion");
            table.line(|ui| choice(ui, track, device, o::PERCUSSION, &o::PERCUSSIONS, strike));
            table.row("Level", |ui| choice(ui, track, device, o::PERCUSSION_LEVEL, &o::PERCUSSION_LEVELS, strike));
            table.row("Decay", |ui| choice(ui, track, device, o::PERCUSSION_DECAY, &o::PERCUSSION_DECAYS, strike));
            table.explain("Struck by a note played with every other key up, on the second or third harmonic. While it is on the 1' drawbar is silent, as it takes that one's contacts; at Normal the others are 3 dB down");
            let scan = theme::violet();
            table.heading("Vibrato");
            table.line(|ui| choice(ui, track, device, o::VIBRATO, &o::VIBRATOS, scan));
            table.explain("V is a vibrato, C the chorus it makes with the sound itself, each deeper from 1 to 3. The percussion goes round it");
        });
        let keys = theme::solo();
        row.block(|table| {
            table.heading("Keys");
            knobs(table, track, device, session, keys, &[(o::CLICK, "Click"), (o::LEAKAGE, "Leakage"), (o::TUNE, "Tune"), (o::VELOCITY, "Velocity")]);
            table.explain("Click is how suddenly a key's nine contacts close, and how they bounce; Leakage how much of the other wheels comes through. At no Velocity every key is as loud, as on the original");
            mpe(table, track, device, session);
        });
        let tube = theme::arm();
        row.block(|table| {
            table.heading("Amplifier");
            knobs(table, track, device, session, tube, &[(o::SWELL, "Swell"), (o::DRIVE, "Drive"), (o::TONE, "Tone"), (o::VOLUME, "Volume")]);
            table.explain("Swell is the pedal, before the tubes: further down it drives them harder, and it leaves more of the lows as it comes up");
        });
        row.block(|table| {
            table.heading_with("Speaker", |ui| choice(ui, track, device, o::SPEAKER, &o::SPEAKERS, rotors[0]));
            if direct {
                table.explain("Direct is the amplifier's own sound, past the speaker and its microphones. For a speaker that stands still, use Rotary at Stop");
                table.ui().disable();
            }
            table.line(|ui| choice(ui, track, device, o::ROTARY + r::SPEED, &r::SPEEDS, rotors[0]));
            knobs(table, track, device, session, rotors[0], &KNOBS.map(|(index, name)| (o::ROTARY + index, name)));
        });
    });
}
