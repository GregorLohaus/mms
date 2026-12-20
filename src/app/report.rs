//! The report box (see `crate::report`): what the app notes of itself each frame, the state it
//! puts in a report, the box the message is written in, and the notices about what came of it. In a
//! session, a guest's report goes to the host, whose mms starts Claude there.

use std::fmt::Write;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, ViewportCommand};

use super::App;
use super::commands::Reply;
use crate::keymap::Action;
use crate::multiplayer::Said;
use crate::report::{self, Moment, Notice};
#[cfg(feature = "report")]
use crate::report::claude::{self, Agent, Halt};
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

/// How many guests' reports are looked into at a time: each is a session of Claude here.
#[cfg(feature = "report")]
const GUESTS_AT_ONCE: usize = 3;

#[derive(Default)]
enum Stage {
    #[default]
    Closed,
    /// Waiting for the picture of the window, which is to be without the box.
    Picture(Moment, Instant),
    Open(Arc<Moment>),
}

/// Where a report goes.
#[derive(Clone, PartialEq, Default)]
enum To {
    /// Claude on the computer of the session's host.
    #[default]
    Host,
    /// A session on this one, going on or new.
    #[cfg(feature = "report")]
    Here(Option<String>),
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

/// How far a report is that is being sent.
enum Sending {
    /// Being made up for the host.
    Packing(Receiver<Box<crate::multiplayer::Report>>),
    /// With the host, who says whether they took it.
    There,
    #[cfg(feature = "report")]
    Here(Receiver<Result<String, String>>),
}

#[derive(Default)]
pub(super) struct Reporter {
    stage: Stage,
    /// Kept when the box is closed without sending.
    message: String,
    to: To,
    #[cfg(feature = "report")]
    agents: Vec<Agent>,
    #[cfg(feature = "report")]
    listing: Option<Receiver<Vec<Agent>>>,
    sending: Option<Sending>,
    /// What there is to tell of reports that were sent, until each is closed.
    notices: Arc<Mutex<Vec<Notice>>>,
    /// Counts the guests' reports being looked into.
    #[cfg(feature = "report")]
    guests: Arc<()>,
    error: Option<String>,
    /// The box has just opened, or a session was picked: typing goes into the field.
    opened: bool,
    /// The message's field, while the box is open.
    field: Option<egui::Id>,
    /// Escape was pressed in it.
    escaped: bool,
    seen: Seen,
}

impl Reporter {
    fn close(&mut self) {
        self.stage = Stage::Closed;
        self.field = None;
    }
}

fn add_notice(notices: &Mutex<Vec<Notice>>, notice: Notice) {
    let mut notices = notices.lock().unwrap_or_else(|e| e.into_inner());
    notices.retain(|n| n.key != notice.key);
    notices.push(notice);
}

#[cfg(feature = "report")]
fn halted(short: &str, name: String, halt: Halt) -> Notice {
    Notice { key: short.into(), title: halt.title().into(), text: name, attach: Some(format!("claude attach {short}")) }
}

impl App {
    /// Once a frame, when all else is done: notes what happened in it, and shows the box.
    pub(super) fn report(&mut self, ctx: &egui::Context) {
        #[cfg(feature = "report")]
        self.guests_reports(ctx);
        for notice in self.multiplayer.iter_mut().flat_map(|m| m.notices.drain(..)) {
            add_notice(&self.reporter.notices, notice);
        }
        self.report_notices(ctx);
        let host = self.multiplayer.as_ref().and_then(|m| m.takes_reports()).map(String::from);
        report::turn(cfg!(feature = "report") || host.is_some());
        if !report::is_on() {
            return self.reporter.close();
        }
        report::pointer(ctx);
        self.note_changes();
        if ctx.input_mut(|i| crate::keymap::pressed(i, Action::Report)) {
            self.open_report(ctx);
        }
        self.report_box(ctx, host);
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

    /// The app as it is now, but for a picture of it.
    fn moment(&mut self, ctx: &egui::Context) -> Moment {
        let state = self.report_state(ctx);
        let project = self.audio.plugins.with_states(&self.project);
        Moment::new(state, crate::file::without_media(&project, &self.session.selection, &self.history))
    }

    /// Takes the moment as it is and asks for a picture of it; the box opens once that is there.
    pub(super) fn open_report(&mut self, ctx: &egui::Context) {
        if !matches!(self.reporter.stage, Stage::Closed) {
            return;
        }
        self.reporter.stage = Stage::Picture(self.moment(ctx), Instant::now());
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::new(Picture)));
        ctx.request_repaint();
        #[cfg(feature = "report")]
        {
            let (tx, rx) = channel();
            let waker = self.waker.clone();
            std::thread::spawn(move || {
                let _ = tx.send(claude::agents());
                waker();
            });
            self.reporter.listing = Some(rx);
        }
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
                let _ = writeln!(history, "    {op}");
            }
            if entry.ops.len() > OPS {
                let _ = writeln!(history, "    … {} more", entry.ops.len() - OPS);
            }
        }
        let mut queries: Vec<String> = ["state", "clips", "sections", "layout", "settings", "projects", "exports", "render-status", "session", "missing-plugins"].map(String::from).to_vec();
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

    /// `host`: whose Claude takes reports, for a guest in a session of someone who runs a dev build.
    fn report_box(&mut self, ctx: &egui::Context, host: Option<String>) {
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
            reporter.to = To::Host;
            reporter.error = None;
            reporter.opened = true;
        }
        #[cfg(feature = "report")]
        {
            if host.is_none() && reporter.to == To::Host {
                reporter.to = To::Here(None);
            }
            if let Some(agents) = reporter.listing.as_ref().and_then(|l| l.try_recv().ok()) {
                reporter.agents = agents;
                reporter.listing = None;
            }
        }
        // How it went: a message for the status line once it is there, or why it isn't.
        let there = host.as_ref().map(|h| format!("Sent to Claude on {h}'s computer"));
        let sent: Option<Result<String, String>> = match &reporter.sending {
            None => None,
            #[cfg(feature = "report")]
            Some(Sending::Here(result)) => result.try_recv().ok().map(|r| r.map(|session| format!("Sent to Claude: session {session}"))),
            Some(Sending::Packing(_) | Sending::There) if there.is_none() => Some(Err("The session is over, so it didn't get to the host".into())),
            Some(Sending::Packing(packed)) => {
                if let (Ok(report), Some(m)) = (packed.try_recv(), &self.multiplayer) {
                    m.say(Said::Report(report));
                    reporter.sending = Some(Sending::There);
                }
                None
            }
            Some(Sending::There) => self.multiplayer.as_mut().and_then(|m| m.reported.take()).map(|r| r.map(|()| there.unwrap_or_default())),
        };
        match sent {
            Some(Ok(done)) => {
                reporter.sending = None;
                reporter.close();
                reporter.message.clear();
                self.session.status = Some((done, Instant::now()));
            }
            Some(Err(e)) => {
                reporter.sending = None;
                reporter.error = Some(e);
            }
            None => {}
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
                let hosts = host.as_ref().map(|h| format!("Claude on {h}'s computer"));
                #[cfg(feature = "report")]
                form.row("To", |ui| {
                    let agents = reporter.agents.iter().map(|a| (To::Here(Some(a.id.clone())), if a.running { format!("{} (a copy)", a.name) } else { a.name.clone() }));
                    let here = std::iter::once((To::Here(None), if hosts.is_some() { "New session here" } else { "New session" }.to_string()));
                    let choices: Vec<_> = hosts.map(|h| (To::Host, h)).into_iter().chain(here).chain(agents).collect();
                    let to = reporter.to.clone();
                    widgets::Dropdown::new("report_to").show_value(ui, &mut reporter.to, choices);
                    reporter.opened |= reporter.to != to;
                });
                #[cfg(not(feature = "report"))]
                form.text("To", hosts.unwrap_or_default());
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
            let (waker, message) = (self.waker.clone(), reporter.message.trim().to_string());
            match &reporter.to {
                To::Host => {
                    let (tx, packed) = channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(Box::new(moment.for_host(&message)));
                        waker();
                    });
                    reporter.sending = Some(Sending::Packing(packed));
                }
                #[cfg(feature = "report")]
                To::Here(to) => {
                    let (tx, result) = channel();
                    let (to, notices) = (to.clone(), reporter.notices.clone());
                    std::thread::spawn(move || {
                        let sent = claude::send(&claude::Report::Here { message, moment }, to.as_deref());
                        let session = sent.as_ref().ok().cloned();
                        let _ = tx.send(sent);
                        waker();
                        let Some(short) = session else { return };
                        claude::watch(&short, |name, halt| {
                            add_notice(&notices, halted(&short, name, halt));
                            waker();
                        });
                    });
                    reporter.sending = Some(Sending::Here(result));
                }
            }
        } else if !open && !sending {
            reporter.close();
        }
    }

    /// Starts a session of Claude here for each report that came from a guest in a session hosted
    /// here, and tells them how it goes.
    #[cfg(feature = "report")]
    fn guests_reports(&mut self, ctx: &egui::Context) {
        let mut came = Vec::new();
        for m in self.multiplayer.iter_mut().chain(self.parked.iter_mut().flatten().filter_map(|p| p.multiplayer.as_mut())) {
            let people = m.others().into_iter().map(String::from).collect::<Vec<_>>();
            let arrived = std::mem::take(&mut m.arrived);
            came.extend(arrived.into_iter().filter_map(|(from, report)| Some((m.title.clone(), people.clone(), from, report, m.speaker()?))));
        }
        for (project, mut others, from, report, tell) in came {
            let seat = from.seat;
            if Arc::strong_count(&self.reporter.guests) > GUESTS_AT_ONCE {
                tell(Said::Reported { seat, result: Err(format!("Claude is looking into {GUESTS_AT_ONCE} reports there already. Send it again once one is done")) });
                continue;
            }
            others.retain(|name| *name != from.name);
            self.session.status = Some((format!("{} sent a report to Claude here", from.name), Instant::now()));
            let here = self.moment(ctx);
            let (busy, notices, waker) = (self.reporter.guests.clone(), self.reporter.notices.clone(), self.waker.clone());
            std::thread::spawn(move || {
                let _busy = busy;
                let about = report.message.split_whitespace().take(12).collect::<Vec<_>>().join(" ");
                let sent = claude::send(&claude::Report::Guest { from, project, others, report, here }, None);
                tell(Said::Reported { seat, result: sent.as_ref().map(|_| ()).map_err(|_| "Claude couldn't be started on the host's computer".into()) });
                let short = match sent {
                    Ok(short) => short,
                    Err(e) => {
                        add_notice(&notices, Notice { key: about.clone(), title: "A guest's report didn't reach Claude".into(), text: format!("{about}: {e}"), attach: None });
                        return waker();
                    }
                };
                claude::watch(&short, |name, halt| {
                    if halt != Halt::Blocked {
                        tell(Said::Tell { seat, title: halt.title().into(), text: format!("Your report to the host: {about}") });
                    }
                    add_notice(&notices, halted(&short, name, halt));
                    waker();
                });
            });
        }
    }

    /// Shows, up from the bottom right corner, what came of reports that were sent, each until it
    /// is closed: nobody may be looking when it comes.
    fn report_notices(&mut self, ctx: &egui::Context) {
        let mut up = NOTICE_GAP;
        self.reporter.notices.lock().unwrap_or_else(|e| e.into_inner()).retain(|notice| {
            let mut open = true;
            let shown = egui::Window::new(&notice.title)
                .id(egui::Id::new(("report_notice", &notice.key)))
                .title_bar(false)
                .resizable(false)
                .anchor(egui::Align2::RIGHT_BOTTOM, [-NOTICE_GAP, -up])
                .frame(window::frame(ctx))
                .show(ctx, |ui| {
                    ui.set_width(NOTICE_W);
                    open = !window::header(ui, &notice.title, None, |_| {});
                    widgets::form(ui, |form| {
                        form.paragraph(&notice.text);
                        if let Some(attach) = &notice.attach
                            && form.button(&format!("Copy \"{attach}\""), true).on_hover_text("Run it in a terminal to read the answer").clicked()
                        {
                            form.ui().ctx().copy_text(attach.clone());
                        }
                    });
                });
            up += shown.map_or(0.0, |s| s.response.rect.height() + NOTICE_GAP);
            open
        });
    }

    /// Opens the box over the control socket, `message` written in it.
    pub(super) fn report_with(&mut self, ctx: &egui::Context, message: String) -> Result<(), String> {
        if !report::is_on() {
            return Err("Reports need a dev build (--features report), here or at the host of a session this is in".into());
        }
        if !message.is_empty() {
            self.reporter.message = message;
        }
        self.open_report(ctx);
        Ok(())
    }
}
