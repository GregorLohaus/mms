//! Tells those who make mms what went wrong, with what was done just before it and the state the app
//! was in. Dev builds (`--features report`) tell a Claude Code session on this computer (`claude`),
//! all others the report server (`server`). The guests of one who hosts a session with a dev build
//! can tell Claude on the host's computer instead.
//!
//! The app notes what is done in it as it goes (`note`). When the report box opens, the window is
//! looked at (`Look`): a picture of it, and in words what is on it and has the keyboard. The message
//! can have pictures of parts of it too (`Shot`). Sending it takes a `Moment`: those, the notes, the
//! app's state and the project. From there it goes to `claude` or `server`, or over the session to the
//! host's `claude`.

#[cfg(feature = "report")]
pub mod claude;
pub mod look;
pub mod place;
pub mod screen;
#[cfg(not(feature = "report"))]
pub mod server;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime};

use eframe::egui::{self, ColorImage, Event, Id, LayerId, Order, Pos2};

use screen::Screen;

/// What the report box is called. What is done in it isn't noted.
pub const BOX: &str = if cfg!(feature = "report") { "Report to Claude" } else { "Report a Problem" };

/// How many notes are kept.
const KEPT: usize = 400;

/// How many pictures of parts of the window a report has that goes to another computer.
const SHOTS: usize = 20;

struct Note {
    text: String,
    first: Instant,
    last: Instant,
    times: usize,
}

struct Log {
    notes: VecDeque<Note>,
    /// Where the button held now went down, and what of the project is there.
    press: Option<(Pos2, Option<String>)>,
}

static LOG: Mutex<Log> = Mutex::new(Log { notes: VecDeque::new(), press: None });

fn log() -> MutexGuard<'static, Log> {
    LOG.lock().unwrap_or_else(|e| e.into_inner())
}

impl Log {
    /// Adds a note; one the same as the last only counts it again.
    fn add(&mut self, text: String) {
        let now = Instant::now();
        if let Some(last) = self.notes.back_mut().filter(|n| n.text == text) {
            last.last = now;
            last.times += 1;
            return;
        }
        if self.notes.len() == KEPT {
            self.notes.pop_front();
        }
        self.notes.push_back(Note { text, first: now, last: now, times: 1 });
    }

    /// The notes, oldest first, each with how many seconds before `now` it was.
    fn text(&self, now: Instant) -> String {
        let ago = |t: Instant| now.saturating_duration_since(t).as_secs_f64();
        let line = |n: &Note| match n.times {
            1 => format!("-{:.2}s  {}\n", ago(n.first), n.text),
            times => format!("-{:.2}s  {} (×{times}, until -{:.2}s)\n", ago(n.first), n.text, ago(n.last)),
        };
        self.notes.iter().map(line).collect()
    }
}

/// Notes something done in the app, or that it did.
pub fn note(text: impl Into<String>) {
    log().add(text.into());
}

/// Notes a command that came over the socket, of `words`. Not the code and the password that let
/// others into a session, and of what is typed only that it is.
pub fn command(line: &str, words: &[String]) {
    let kept = match words.first().map(String::as_str) {
        Some("session") => 2,
        Some("type") => 1,
        _ => usize::MAX,
    };
    let said = if kept < words.len() { words[..kept].join(" ") } else { line.to_string() };
    note(format!("socket: {said}"));
}

/// Notes the keys in a frame's raw input, before anything takes them. Text typed into a field is
/// noted only as typing.
pub fn keys(events: &[Event], typing: bool) {
    let mut log = log();
    for event in events {
        match event {
            Event::Key { key, pressed: true, modifiers, .. } if !typing || modifiers.command || modifiers.ctrl => {
                log.add(format!("key {}{}", modifiers_text(*modifiers), key.name()));
            }
            Event::Copy => log.add("key Cmd+C".into()),
            Event::Cut => log.add("key Cmd+X".into()),
            Event::Paste(_) => log.add("key Cmd+V".into()),
            Event::Text(_) if typing => log.add("typing in a text field".into()),
            _ => {}
        }
    }
}

/// Notes a frame's clicks, drags and scrolling, once all is drawn: which control they worked, as
/// `screen` has it (a frame that a button is let go in is to make one), and what of the project is
/// there. `view` is the view the pointer is in, and `on` tells what it is on now.
pub fn pointer(ctx: &egui::Context, screen: Option<&Screen>, view: Option<&str>, on: impl Fn() -> Option<String>) {
    let events: Vec<Event> = ctx.input(|i| i.events.iter().filter(|e| matches!(e, Event::PointerButton { .. } | Event::MouseWheel { .. } | Event::Zoom(_))).cloned().collect());
    if events.is_empty() {
        return;
    }
    let widget = ctx.interaction_snapshot(|s| s.clicked.or(s.drag_stopped));
    let own = LayerId::new(Order::Middle, Id::new(BOX));
    let place = view.map_or("outside the panels (a window, a menu or the top bar)".to_string(), |v| format!("in {v}"));
    let at = |pos: Pos2, on: Option<String>| format!("{:.0},{:.0}{}", pos.x, pos.y, on.map_or(String::new(), |on| format!(" ({on})")));
    for event in events {
        match event {
            Event::PointerButton { pos, pressed: true, .. } => log().press = (ctx.layer_id_at(pos) != Some(own)).then(|| (pos, on())),
            Event::PointerButton { pos, button, pressed: false, modifiers } => {
                let Some((from, there)) = log().press.take() else { continue };
                // What it goes on being on is said once.
                let to = on().filter(|on| there.as_ref() != Some(on));
                let how = format!("{}{button:?}", modifiers_text(modifiers));
                let what = screen.and_then(|s| s.worked(widget, from)).unwrap_or("nothing known".into());
                note(match from.distance(pos) < 6.0 {
                    true => format!("{} {how} on {what} at {}", if ctx.input(|i| i.pointer.button_double_clicked(button)) { "double-click" } else { "click" }, at(from, there)),
                    false => format!("drag {how} of {what} from {} to {}", at(from, there), at(pos, to)),
                });
            }
            Event::MouseWheel { modifiers, .. } => note(format!("scroll {}{place}", modifiers_text(modifiers))),
            Event::Zoom(_) => note(format!("pinch {place}")),
            _ => {}
        }
    }
}

fn modifiers_text(m: egui::Modifiers) -> String {
    [(m.command, "Cmd+"), (m.ctrl && !m.command, "Ctrl+"), (m.shift, "Shift+"), (m.alt, "Alt+")].into_iter().filter(|(on, _)| *on).map(|(_, text)| text).collect()
}

/// A picture of a part of the window that a message speaks of.
#[derive(Clone)]
pub struct Shot {
    /// They count up in a report.
    pub number: u32,
    pub picture: Arc<ColorImage>,
    /// What it shows, in words.
    pub shows: String,
}

impl Shot {
    /// What stands for it in the message.
    pub fn mark(number: u32) -> String {
        format!("[Screenshot {number}]")
    }
}

/// What a report has: what was done and how the app is now, how its window was when the report box
/// opened, and the pictures that go with the message.
pub struct Moment {
    at: SystemTime,
    actions: String,
    /// Parts of the app's state: a heading and its text.
    state: Vec<(String, String)>,
    /// The project as a `.mmsp` with its history, media left out.
    project: Result<Vec<u8>, String>,
    /// The window as it was: in words, and as a picture.
    pub window: Option<(String, Option<Arc<ColorImage>>)>,
    pub shots: Vec<Shot>,
}

impl Moment {
    pub fn new(state: Vec<(String, String)>, project: Result<Vec<u8>, String>) -> Self {
        Self { at: SystemTime::now(), actions: log().text(Instant::now()), state, project, window: None, shots: Vec::new() }
    }

    /// What was done and how the app is, as it goes into a report.
    fn text(&self) -> String {
        let exe = std::env::current_exe().unwrap_or_default();
        let built = exe.metadata().and_then(|m| m.modified()).ok().and_then(|built| self.at.duration_since(built).ok());
        let mut out = format!(
            "- mms {} ({} build), built {} before this\n- Computer: {}\n",
            env!("CARGO_PKG_VERSION"),
            if cfg!(debug_assertions) { "debug" } else { "release" },
            built.map_or("an unknown time".into(), |d| format!("{} min", d.as_secs() / 60)),
            crate::platform::system(),
        );
        if let Err(e) = &self.project {
            out += &format!("- The project could not be saved here: {e}\n");
        }
        let mut part = |heading: &str, text: &str| out += &format!("\n## {heading}\n\n```\n{}\n```\n", text.trim_end());
        for shot in &self.shots {
            part(&format!("Screenshot {} (screenshot-{0}.png)", shot.number), &shot.shows);
        }
        if let Some((text, picture)) = &self.window {
            part(&format!("The window when the report box was opened ({})", if picture.is_some() { "window.png" } else { "no picture of it could be taken" }), text);
        }
        part("What was done, oldest first (seconds before the report was sent; points of the window)", &self.actions);
        for (heading, text) in &self.state {
            part(heading, text);
        }
        out
    }

    /// As it goes to another computer, with `message`. Takes a moment: call it off the UI's thread.
    pub fn packed(&self, message: &str) -> crate::multiplayer::Report {
        let png = |picture: &ColorImage| crate::control::png(picture).ok().map(Into::into);
        crate::multiplayer::Report {
            message: message.into(),
            text: self.text(),
            project: self.project.clone().map(Into::into),
            window: self.window.as_ref().and_then(|(_, picture)| png(picture.as_ref()?)),
            shots: self.shots.iter().take(SHOTS).filter_map(|s| Some((s.number, png(&s.picture)?))).collect(),
        }
    }
}

/// Something to tell of a report that was sent, shown until it is closed.
pub struct Notice {
    /// One with the same takes its place.
    pub key: String,
    pub title: String,
    pub text: String,
    /// The command that opens the session it went to, if that is on this computer.
    pub attach: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_note_again_is_counted_and_old_ones_go() {
        let mut log = Log { notes: VecDeque::new(), press: None };
        for _ in 0..3 {
            log.add("scroll in Arranger".into());
        }
        log.add("key Cmd+E".into());
        let text = log.text(Instant::now());
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("scroll in Arranger (×3"), "{text}");
        for i in 0..KEPT {
            log.add(i.to_string());
        }
        assert_eq!(log.notes.len(), KEPT);
        assert_eq!(log.notes[0].text, "0");
    }

    #[test]
    fn typed_text_and_what_lets_others_in_are_not_kept() {
        keys(&[Event::Text("secret words".into())], true);
        for line in ["session host hunter2", "session join 7K2QF-M4XDP hunter2", "session", "type hunter2", "track-name 1 Choir"] {
            command(line, &crate::control::split(line));
        }
        let text = log().text(Instant::now());
        assert!(text.contains("typing in a text field") && !text.contains("secret"), "{text}");
        for noted in ["session host\n", "session join\n", "session\n", "type\n", "track-name 1 Choir\n"] {
            assert!(text.contains(&format!("socket: {noted}")), "{noted} in {text}");
        }
        assert!(!text.contains("hunter2") && !text.contains("7K2QF"), "{text}");
    }
}
