//! Tells a Claude Code session what went wrong, with what was done just before it and the state the
//! app was in: in dev builds (`--features report`), and for the guests of one who hosts a session
//! with such a build, whose reports go to Claude on the host's computer.
//!
//! The app notes what is done in it as it goes (`note`). Opening the report box takes a `Moment`:
//! those notes, the app's state, the project and a picture of the window, all as they were then.
//! From there it goes to `claude`, or over the session to the host's.

#[cfg(feature = "report")]
pub mod claude;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime};

use eframe::egui::{self, Event, output::OutputEvent};

/// How many notes are kept.
const KEPT: usize = 400;

struct Note {
    text: String,
    first: Instant,
    last: Instant,
    times: usize,
}

struct Log {
    notes: VecDeque<Note>,
    /// The view under the pointer, this frame.
    over: Option<&'static str>,
    /// Where the button held now went down, and in which view.
    press: Option<(egui::Pos2, Option<&'static str>)>,
}

static LOG: Mutex<Log> = Mutex::new(Log { notes: VecDeque::new(), over: None, press: None });

/// Whether a report can be sent from here, so notes are kept for one.
static ON: AtomicBool = AtomicBool::new(cfg!(feature = "report"));

pub fn is_on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Says whether a report can be sent from here. The notes go once it can't.
pub fn turn(on: bool) {
    if ON.swap(on, Ordering::Relaxed) && !on {
        log().notes.clear();
    }
}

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
    if is_on() {
        log().add(text.into());
    }
}

/// Says which view the pointer is over, as it is drawn.
pub fn over(view: &'static str) {
    if is_on() {
        log().over = Some(view);
    }
}

/// Notes the keys in a frame's raw input, before anything takes them. Text typed into a field is
/// noted only as typing.
pub fn keys(events: &[Event], typing: bool) {
    if !is_on() {
        return;
    }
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

/// Notes a frame's clicks, drags and scrolling, and the widgets they worked. Call it once all is drawn.
pub fn pointer(ctx: &egui::Context) {
    let events: Vec<Event> = ctx.input(|i| i.events.iter().filter(|e| matches!(e, Event::PointerButton { .. } | Event::MouseWheel { .. } | Event::Zoom(_))).cloned().collect());
    let widgets = ctx.output(|o| o.events.clone());
    let mut log = log();
    let over = log.over.take();
    let place = |view: Option<&str>| view.map_or("outside the panels (a window, menu or the top bar)".to_string(), |v| format!("in {v}"));
    for event in events {
        match event {
            Event::PointerButton { pos, pressed: true, .. } => log.press = Some((pos, over)),
            Event::PointerButton { pos, button, pressed: false, modifiers } => {
                let Some((from, view)) = log.press.take() else { continue };
                let how = format!("{}{button:?}", modifiers_text(modifiers));
                let text = match from.distance(pos) < 6.0 {
                    true => format!("click {how} at {:.0},{:.0} {}", pos.x, pos.y, place(view)),
                    false => format!("drag {how} from {:.0},{:.0} to {:.0},{:.0} {}", from.x, from.y, pos.x, pos.y, place(view)),
                };
                log.add(text);
            }
            Event::MouseWheel { modifiers, .. } => log.add(format!("scroll {}{}", modifiers_text(modifiers), place(over))),
            Event::Zoom(_) => log.add(format!("pinch {}", place(over))),
            _ => {}
        }
    }
    for event in widgets {
        let (verb, info) = match &event {
            OutputEvent::Clicked(info) => ("clicked", info),
            OutputEvent::DoubleClicked(info) => ("double-clicked", info),
            OutputEvent::ValueChanged(info) if info.current_text_value.is_none() => ("changed", info),
            _ => continue,
        };
        if let Some(label) = info.label.as_ref().filter(|l| !l.is_empty()) {
            log.add(format!("  {verb} {:?} \"{label}\"", info.typ));
        }
    }
}

fn modifiers_text(m: egui::Modifiers) -> String {
    [(m.command, "Cmd+"), (m.ctrl && !m.command, "Ctrl+"), (m.shift, "Shift+"), (m.alt, "Alt+")].into_iter().filter(|(on, _)| *on).map(|(_, text)| text).collect()
}

/// The app as it was when the report box was opened.
pub struct Moment {
    at: SystemTime,
    actions: String,
    /// Parts of the app's state: a heading and its text.
    state: Vec<(String, String)>,
    /// The project as a `.mmsp` with its history, media left out.
    project: Result<Vec<u8>, String>,
    pub picture: Option<Arc<egui::ColorImage>>,
}

impl Moment {
    pub fn new(state: Vec<(String, String)>, project: Result<Vec<u8>, String>) -> Self {
        Self { at: SystemTime::now(), actions: log().text(Instant::now()), state, project, picture: None }
    }

    /// What was done and how the app was, as it goes into a report.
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
        match (&self.project, &self.picture) {
            (Err(e), _) => out += &format!("- The project could not be saved here: {e}\n"),
            (_, None) => out += "- No picture of the window\n",
            _ => {}
        }
        out += &format!("\n## What was done, oldest first (seconds before the report; points of the window)\n\n```\n{}```\n", self.actions);
        for (heading, text) in &self.state {
            out += &format!("\n## {heading}\n\n```\n{}\n```\n", text.trim_end());
        }
        out
    }

    /// As it goes to the host of a session, with `message`. Takes a moment: call it off the UI's
    /// thread.
    pub fn for_host(&self, message: &str) -> crate::multiplayer::Report {
        crate::multiplayer::Report {
            message: message.into(),
            text: self.text(),
            project: self.project.clone().map(Into::into),
            picture: self.picture.as_ref().and_then(|p| crate::control::png(p).ok()).map(Into::into),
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
        let mut log = Log { notes: VecDeque::new(), over: None, press: None };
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
    fn typed_text_is_not_kept() {
        turn(true);
        keys(&[Event::Text("secret words".into())], true);
        let text = log().text(Instant::now());
        assert!(text.contains("typing in a text field") && !text.contains("secret"), "{text}");
    }
}
