//! The computer keyboard as a MIDI keyboard. While it is on, the keys play notes the way a MIDI
//! input does (into the open device editor's track, else the selected track). They are taken out
//! of the input before the shortcuts look at it, so a shortcut on a playing key (without Command,
//! Control or Option) waits, and every other shortcut works. Keys go by where they sit, not what
//! they print, so the piano is the same on any layout.

use eframe::egui::{Context, Event, Key};

use crate::audio::{LiveEvent, LiveSender};
use crate::keymap::Action;

/// The piano: A is the lowest C, the row of letters the white keys and the row above the black.
const PIANO: [(Key, u8); 18] = [
    (Key::A, 0),
    (Key::W, 1),
    (Key::S, 2),
    (Key::E, 3),
    (Key::D, 4),
    (Key::F, 5),
    (Key::T, 6),
    (Key::G, 7),
    (Key::Y, 8),
    (Key::H, 9),
    (Key::U, 10),
    (Key::J, 11),
    (Key::K, 12),
    (Key::O, 13),
    (Key::L, 14),
    (Key::P, 15),
    (Key::Semicolon, 16),
    (Key::Quote, 17),
];

const VELOCITY_STEP: u8 = 20;

pub struct KeyboardMidi {
    pub on: bool,
    /// The note the A key plays.
    pub base: u8,
    /// 1 to 127.
    pub velocity: u8,
    /// The keys held down and the notes they started.
    held: Vec<(Key, u8)>,
    /// The octave or velocity changed this frame: worth saying, as it is easy to change by accident.
    pub changed: bool,
}

impl Default for KeyboardMidi {
    fn default() -> Self {
        Self { on: false, base: 60, velocity: 100, held: Vec::new(), changed: false }
    }
}

impl KeyboardMidi {
    /// What the keys do, for a hover text.
    pub fn help() -> String {
        let key = |a| crate::keymap::text(a);
        format!(
            "Play notes on the computer keyboard; shortcuts on these keys wait meanwhile\n\
             A S D F G H J K L ; '   white keys\n\
             W E T Y U O P   black keys\n\
             {} / {}   octave down / up\n\
             {} / {}   velocity down / up",
            key(Action::KeysOctaveDown),
            key(Action::KeysOctaveUp),
            key(Action::KeysVelocityDown),
            key(Action::KeysVelocityUp)
        )
    }

    /// Takes the keys that play out of this frame's input and sends their notes to `live`. Says
    /// whether it played anything.
    pub fn handle(&mut self, ctx: &Context, live: &LiveSender) -> bool {
        // A drop-down's open list takes the letters as typed to find a choice.
        let typing = ctx.wants_keyboard_input() || crate::ui::widgets::list_open(ctx);
        if !self.on || !ctx.input(|i| i.focused) || crate::ui::widgets::question_open(ctx) {
            self.release_all(live);
            return false;
        }
        if typing {
            return false;
        }
        let mut played = false;
        let mut notes = Vec::new();
        let before = (self.base, self.velocity);
        // Its own shortcuts first, so a key they use isn't taken for a note.
        let pressed = |action| ctx.input_mut(|i| crate::keymap::pressed(i, action));
        if pressed(Action::KeysOctaveDown) {
            self.base = self.base.saturating_sub(12);
        }
        if pressed(Action::KeysOctaveUp) && self.base <= 127 - 12 - 17 {
            self.base += 12;
        }
        if pressed(Action::KeysVelocityDown) {
            self.velocity = self.velocity.saturating_sub(VELOCITY_STEP).max(1);
        }
        if pressed(Action::KeysVelocityUp) {
            self.velocity = (self.velocity + VELOCITY_STEP).min(127);
        }
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                let Event::Key { key, physical_key, pressed, repeat, modifiers } = e else { return true };
                if modifiers.command || modifiers.ctrl || modifiers.alt {
                    return true;
                }
                let key = physical_key.unwrap_or(*key);
                if let Some(&(_, step)) = PIANO.iter().find(|(k, _)| *k == key) {
                    if !repeat {
                        notes.push((key, step, *pressed));
                    }
                    return false;
                }
                true
            });
        });
        self.changed |= (self.base, self.velocity) != before;
        for (key, step, pressed) in notes {
            if pressed {
                if self.held.iter().any(|(k, _)| *k == key) {
                    continue;
                }
                let pitch = (self.base + step).min(127);
                live.send(LiveEvent::Note { channel: 0, pitch, velocity: self.velocity as f32 / 127.0 });
                self.held.push((key, pitch));
                played = true;
            } else if let Some(i) = self.held.iter().position(|(k, _)| *k == key) {
                let (_, pitch) = self.held.remove(i);
                live.send(LiveEvent::Note { channel: 0, pitch, velocity: 0.0 });
            }
        }
        played
    }

    /// Where the keyboard plays, for a status message.
    pub fn describe(&self) -> String {
        format!("Keyboard MIDI: A plays {}, velocity {}", crate::ui::piano_roll::note_name(self.base), self.velocity)
    }

    /// Lets go of every note still held: when the mode is turned off, the window loses focus or a
    /// question opens.
    fn release_all(&mut self, live: &LiveSender) {
        for (_, pitch) in self.held.drain(..) {
            live.send(LiveEvent::Note { channel: 0, pitch, velocity: 0.0 });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    #[test]
    fn a_question_silences_the_keys() {
        let ctx = Context::default();
        let mut keys = KeyboardMidi { on: true, ..Default::default() };
        let mut frame = |question: bool, pressed: &[Key]| {
            let press = |key: &Key| Event::Key { key: *key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
            let input = egui::RawInput { events: pressed.iter().map(press).collect(), focused: true, ..Default::default() };
            let mut played = false;
            let _ = ctx.run(input, |ctx| {
                played = keys.handle(ctx, &LiveSender::default());
                if question {
                    egui::Modal::new(egui::Id::new("question")).show(ctx, |ui| ui.label("Save?"));
                }
            });
            (played, keys.held.len())
        };
        assert_eq!(frame(false, &[Key::A]), (true, 1));
        assert_eq!(frame(true, &[]), (false, 1), "it opens");
        assert_eq!(frame(true, &[Key::S]), (false, 0), "what is held is let go, and nothing plays");
        frame(false, &[]);
        assert_eq!(frame(false, &[Key::D]), (true, 1), "answered, they play again");
    }
}
