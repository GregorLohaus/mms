//! The report box (see `crate::report`): what the app notes of itself each frame, the state it
//! puts in a report, the box the message is written in, and the notices that a session it went to
//! has finished.

use std::fmt::Write;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, ViewportCommand};

use super::App;
use super::commands::Reply;
use crate::keymap::Action;
use crate::report::{self, Agent, Moment, Notice};
use crate::ui::{widgets, window};

/// Marks the screenshot asked for by the box.
struct Picture;

/// How long the box waits for its picture of the window before it opens without.
const PICTURE_WAIT: Duration = Duration::from_secs(1);

/// How many of the last history entries a report has, and how many changes of each.
const ENTRIES: usize = 30;
const OPS: usize = 12;

/// How wide a notice is, and how far from the window's edges and the next.
const NOTICE_W: f32 = 300.0;
const NOTICE_GAP: f32 = 12.0;

#[derive(Default)]
enum Stage {
    #[default]
    Closed,
    /// Waiting for the picture of the window, which is to be without the box.
    Picture(Moment, Instant),
    Open(Arc<Moment>),
}

/// What the app was like last frame, to note what changed.
#[derive(Default, PartialEq, Clone)]
struct Seen {
    project: usize,
    entries: usize,
    jumps: u64,
    playing: bool,
    recording: bool,
    status: Option<Instant>,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct Reporter {
    stage: Stage,
    /// Kept when the box is closed without sending.
    message: String,
    /// The session to go on with, or a new one.
    to: Option<String>,
    agents: Vec<Agent>,
    listing: Option<Receiver<Vec<Agent>>>,
    sending: Option<Receiver<Result<String, String>>>,
    /// What the threads watching the sessions sent to have to tell, until it is closed.
    notices: Arc<Mutex<Vec<Notice>>>,
    error: Option<String>,
    /// The box has just opened, or a session was picked: typing goes into the field.
    opened: bool,
    /// The message's field, while the box is open.
    field: Option<egui::Id>,
    /// Escape was pressed in it.
    escaped: bool,
    seen: Seen,
}

impl App {
    /// Once a frame, when all else is done: notes what happened in it, and shows the box.
    pub(super) fn report(&mut self, ctx: &egui::Context) {
        report::pointer(ctx);
        self.note_changes();
        if ctx.input_mut(|i| crate::keymap::pressed(i, Action::Report)) {
            self.open_report(ctx);
        }
        self.report_box(ctx);
        self.report_notices(ctx);
    }

    /// Takes Escape pressed in the box from a frame's raw input. Escape also takes the focus from
    /// the field, so the panels, drawn first, would take it as theirs and deselect.
    pub(super) fn report_escape(&mut self, ctx: &egui::Context, events: &mut Vec<egui::Event>) {
        if self.reporter.field.is_some() && ctx.memory(|m| m.focused()) == self.reporter.field {
            let before = events.len();
            events.retain(|e| !matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. }));
            self.reporter.escaped = events.len() < before;
        }
    }

    fn note_changes(&mut self) {
        let transport = &self.session.transport;
        let entries = self.history.entries();
        let now = Seen {
            project: self.front,
            entries: entries.len(),
            jumps: self.history.jumps(),
            playing: transport.playing,
            recording: transport.recording,
            status: self.session.status.as_ref().map(|s| s.1),
            error: self.file_error.clone(),
        };
        let was = std::mem::replace(&mut self.reporter.seen, now.clone());
        if now == was {
            return;
        }
        if now.project != was.project {
            report::note(format!("project \"{}\" in front", self.display_name()));
        } else if now.jumps != was.jumps {
            report::note(format!("history went to entry {} of {}", self.history.cursor(), entries.len()));
        } else if let Some(last) = entries.last().filter(|_| now.entries > was.entries) {
            report::note(format!("edit {}: {} ({} changes)", entries.len(), last.label, last.ops.len()));
        }
        for (on, before, name) in [(now.playing, was.playing, "playing"), (now.recording, was.recording, "recording")] {
            if on != before {
                report::note(format!("{name} {} at beat {:.3}", if on { "on" } else { "off" }, transport.playhead));
            }
        }
        if let Some((message, _)) = self.session.status.as_ref().filter(|_| now.status != was.status) {
            report::note(format!("the app said: {message}"));
        }
        if let Some(error) = now.error.filter(|e| was.error.as_ref() != Some(e)) {
            report::note(format!("error shown: {error}"));
        }
    }

    /// Takes the moment as it is and asks for a picture of it; the box opens once that is there.
    pub(super) fn open_report(&mut self, ctx: &egui::Context) {
        if !matches!(self.reporter.stage, Stage::Closed) {
            return;
        }
        let state = self.report_state(ctx);
        let project = self.audio.plugins.with_states(&self.project);
        let project = crate::file::without_media(&project, &self.session.selection, &self.history);
        self.reporter.stage = Stage::Picture(Moment::new(state, project), Instant::now());
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::new(Picture)));
        ctx.request_repaint();
        let (tx, rx) = channel();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let _ = tx.send(report::agents());
            waker();
        });
        self.reporter.listing = Some(rx);
    }

    /// The app's state, as the control socket's queries tell it, with more of what is selected.
    fn report_state(&mut self, ctx: &egui::Context) -> Vec<(String, String)> {
        let session = &self.session;
        let view = format!("focus={:?} tool={} grid={} snap={}\n{:?}", session.focus, session.tool.key(), session.grid.label(), session.snap().label(), session.selection);
        let mut history = String::new();
        let entries = self.history.entries();
        let _ = writeln!(history, "at entry {} of {}", self.history.cursor(), entries.len());
        for (i, entry) in entries.iter().enumerate().skip(entries.len().saturating_sub(ENTRIES)) {
            let _ = writeln!(history, "{} {} (after {})", i + 1, entry.label, entry.parent);
            for op in entry.ops.iter().take(OPS) {
                let _ = writeln!(history, "    {}", crate::history::op_summary(op));
            }
            if entry.ops.len() > OPS {
                let _ = writeln!(history, "    … {} more", entry.ops.len() - OPS);
            }
        }
        let mut queries: Vec<String> = ["state", "clips", "sections", "layout", "settings", "projects", "exports", "render-status"].map(String::from).to_vec();
        let clips = session.selection.clips.iter().chain(&session.selection.editor_clip).collect::<std::collections::BTreeSet<_>>();
        for clip in clips.into_iter().take(4) {
            queries.extend(["notes", "note-layer", "clip-slice", "markers"].map(|query| format!("{query} {}", clip.0)));
        }
        if let Some(track) = session.selection.track.and_then(|id| self.project.track(id)) {
            for device in &track.devices {
                queries.extend(["params", "modulators"].map(|query| format!("{query} {}", device.id.0)));
            }
        }
        let mut state = vec![("Focus, tool and selection".to_string(), view), (format!("The last {ENTRIES} entries of the undo history"), history)];
        for query in queries {
            // A query that doesn't go with what is selected (the notes of an audio clip) is left out.
            let args = crate::control::split(&query);
            if let Ok(Reply::Now(text)) = self.run(ctx, &args[0], &args)
                && let Some(text) = text.strip_prefix("ok").map(str::trim).filter(|t| !t.is_empty())
            {
                state.push((format!("`{query}`"), text.to_string()));
            }
        }
        state
    }

    fn report_box(&mut self, ctx: &egui::Context) {
        let reporter = &mut self.reporter;
        if let Stage::Picture(moment, since) = &mut reporter.stage {
            moment.picture = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { user_data, image, .. } if user_data.data.as_ref().is_some_and(|d| d.is::<Picture>()) => Some(image.clone()),
                    _ => None,
                })
            });
            if moment.picture.is_none() && since.elapsed() < PICTURE_WAIT {
                ctx.request_repaint();
                return;
            }
            if let Stage::Picture(moment, _) = std::mem::take(&mut reporter.stage) {
                reporter.stage = Stage::Open(moment.into());
            }
            reporter.to = None;
            reporter.error = None;
            reporter.opened = true;
        }
        if let Some(agents) = reporter.listing.as_ref().and_then(|l| l.try_recv().ok()) {
            reporter.agents = agents;
            reporter.listing = None;
        }
        if let Some(result) = reporter.sending.as_ref().and_then(|s| s.try_recv().ok()) {
            reporter.sending = None;
            match result {
                Ok(session) => {
                    reporter.stage = Stage::Closed;
                    reporter.field = None;
                    reporter.message.clear();
                    self.session.status = Some((format!("Sent to Claude: session {session}"), Instant::now()));
                }
                Err(e) => reporter.error = Some(e),
            }
        }
        let Stage::Open(moment) = &reporter.stage else { return };
        let moment = moment.clone();
        let sending = reporter.sending.is_some();
        // Before the text field takes it as a new line.
        let mut send = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        let mut open = window::dialog(ctx, "Report to Claude", |_| {}, |ui| {
            widgets::form(ui, |form| {
                form.heading("What went wrong");
                let field = form.line(|ui| ui.add_enabled_ui(!sending, |ui| widgets::text_area(ui, &mut reporter.message)).inner);
                reporter.field = Some(field.id);
                form.row("To", |ui| {
                    let choices = reporter.agents.iter().map(|a| (Some(a.id.clone()), if a.running { format!("{} (a copy)", a.name) } else { a.name.clone() }));
                    let to = reporter.to.clone();
                    widgets::Dropdown::new("report_to").show_value(ui, &mut reporter.to, std::iter::once((None, "New session".to_string())).chain(choices));
                    reporter.opened |= reporter.to != to;
                });
                if std::mem::take(&mut reporter.opened) {
                    field.request_focus();
                }
                form.note("Goes with what you did last, the app's state, the project and a picture of the window, from when this opened.");
                if let Some(error) = &reporter.error {
                    form.warning(error);
                }
                let label = if sending { "Sending…" } else { "Send (Cmd+Enter)" };
                send |= form.button(label, !sending && !reporter.message.trim().is_empty()).clicked();
            });
        });
        open &= !std::mem::take(&mut reporter.escaped);
        if send && !sending && !reporter.message.trim().is_empty() {
            reporter.error = None;
            let (tx, rx) = channel();
            let (waker, message, to) = (self.waker.clone(), reporter.message.trim().to_string(), reporter.to.clone());
            let notices = reporter.notices.clone();
            std::thread::spawn(move || {
                let sent = report::send(&moment, &message, to.as_deref());
                let session = sent.as_ref().ok().cloned();
                let _ = tx.send(sent);
                waker();
                let Some(session) = session else { return };
                report::watch(&session, |notice| {
                    let mut notices = notices.lock().unwrap_or_else(|e| e.into_inner());
                    notices.retain(|n| n.short != notice.short);
                    notices.push(notice);
                    waker();
                });
            });
            reporter.sending = Some(rx);
        } else if !open && !sending {
            reporter.stage = Stage::Closed;
            reporter.field = None;
        }
    }

    /// Shows, up from the bottom right corner, which sessions have finished or wait for an answer,
    /// each until it is closed: nobody may be looking when it comes.
    fn report_notices(&mut self, ctx: &egui::Context) {
        let mut up = NOTICE_GAP;
        self.reporter.notices.lock().unwrap_or_else(|e| e.into_inner()).retain(|notice| {
            let mut open = true;
            let shown = egui::Window::new(notice.halt.title())
                .id(egui::Id::new(("report_notice", &notice.short)))
                .title_bar(false)
                .resizable(false)
                .anchor(egui::Align2::RIGHT_BOTTOM, [-NOTICE_GAP, -up])
                .frame(window::frame(ctx))
                .show(ctx, |ui| {
                    ui.set_width(NOTICE_W);
                    open = !window::header(ui, notice.halt.title(), None, |_| {});
                    widgets::form(ui, |form| {
                        form.paragraph(&notice.name);
                        let attach = format!("claude attach {}", notice.short);
                        if form.button(&format!("Copy \"{attach}\""), true).on_hover_text("Run it in a terminal to read the answer").clicked() {
                            form.ui().ctx().copy_text(attach);
                        }
                    });
                });
            up += shown.map_or(0.0, |s| s.response.rect.height() + NOTICE_GAP);
            open
        });
    }

    /// Opens the box over the control socket, `message` written in it.
    pub(super) fn report_with(&mut self, ctx: &egui::Context, message: String) {
        if !message.is_empty() {
            self.reporter.message = message;
        }
        self.open_report(ctx);
    }
}
