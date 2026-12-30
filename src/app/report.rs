//! The report box (see `crate::report`): what the app notes of itself each frame, the state it
//! puts in a report, the box the message is written in, the pictures of the window it can have, and
//! the notices about what came of it. Where it goes from here is up to the build (`To`). In a session
//! whose host takes reports, a guest's goes to them, whose mms starts Claude there.

use std::fmt::Write;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};

use eframe::egui::{self, ColorImage, Key, Modifiers, TextureHandle, ViewportCommand};

use super::App;
use super::tools::Reply;
use crate::keymap::{self, Action};
use crate::multiplayer::Said;
use crate::report::look::Look;
use crate::report::place::Words;
use crate::report::screen::{self, Screen};
use crate::report::{self, Moment, Notice, Shot};
#[cfg(feature = "report")]
use crate::report::claude::{self, Agent, Halt};
#[cfg(not(feature = "report"))]
use crate::report::server;
use crate::session::{ClipView, Focus};
use crate::ui::pick_area::{Picked, Picker};
use crate::ui::{widgets, window};

/// Marks the screenshot asked for by the box.
struct Picture;

/// How many frames the box waits for its picture of the window before it does without.
const PICTURE_WAIT: u32 = 60;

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
    /// The window is looked at, without the box.
    Looking(Looking),
    /// A part of it is being picked.
    Picking(Box<Picker>),
    Open,
}

struct Looking {
    /// What the window's next frame shows, once that is drawn. Its picture comes some frames later.
    look: Option<Look>,
    /// How many frames more to wait for it.
    wait: u32,
    /// A part of it is picked next, rather than that the box opens.
    pick: bool,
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
    /// Those who make mms, by the report server.
    #[cfg(not(feature = "report"))]
    Makers,
}

impl To {
    /// Where one goes that no host takes.
    #[cfg(feature = "report")]
    const HERE: Self = Self::Here(None);
    #[cfg(not(feature = "report"))]
    const HERE: Self = Self::Makers;

    /// What goes along, so that whoever sends it knows.
    fn says(&self) -> &'static str {
        match self {
            #[cfg(not(feature = "report"))]
            Self::Makers => {
                "Those who make mms get it, with what you did last, the project without its sounds and videos, how the app is when you send it, and how its window was when this opened. Passwords aren't in it, but names of people and files can be."
            }
            _ => "Goes with what you did last, the project, how the app is when you send it, and how its window was when this opened.",
        }
    }
}

/// What the app was like last frame, to note what changed.
#[derive(Default, PartialEq, Clone)]
struct Seen {
    project: usize,
    entries: usize,
    cursor: usize,
    /// How many steps others took, as far as the history here knows.
    theirs: usize,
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
    /// On its way from here. What there is to say comes once it is there.
    Away(Receiver<Result<String, String>>),
}

#[derive(Default)]
pub(super) struct Reporter {
    stage: Stage,
    /// The window when the box opened: in words, and as a picture.
    window: Option<(String, Option<Arc<ColorImage>>)>,
    /// Kept when the box is closed without sending, as are the pictures taken for it: one whose mark
    /// is out of it may come back with an undo.
    message: String,
    shots: Vec<(Shot, TextureHandle)>,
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
    /// The message's field, once the box has opened.
    field: Option<egui::Id>,
    /// Escape was pressed in it.
    escaped: bool,
    seen: Seen,
}

impl Reporter {
    fn close(&mut self) {
        self.stage = Stage::Closed;
        self.window = None;
        self.field = None;
    }

    fn open(&mut self) {
        self.stage = Stage::Open;
        self.opened = true;
    }

    /// Those of the pictures taken that the message speaks of.
    fn shots(&self) -> Vec<Shot> {
        self.shots.iter().map(|(shot, _)| shot).filter(|s| self.message.contains(&Shot::mark(s.number))).cloned().collect()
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

/// What a tool tells, a line for each thing it has and for each of a list.
fn lines(told: &Value) -> String {
    let Value::Object(told) = told else { return told.to_string() };
    let line = |(name, value): (&String, &Value)| match value {
        Value::Array(list) if list.iter().any(Value::is_object) => format!("{name}:\n{}", list.iter().map(|v| format!("  {v}\n")).collect::<String>()),
        value => format!("{name}: {value}\n"),
    };
    told.iter().map(line).collect()
}

impl App {
    /// Once a frame, when all else is done: notes what happened in it, and shows the box.
    pub(super) fn report(&mut self, ctx: &egui::Context) {
        let screen = Screen::read(ctx);
        #[cfg(feature = "report")]
        self.guests_reports(ctx);
        for notice in self.multiplayer.iter_mut().flat_map(|m| m.notices.drain(..)) {
            add_notice(&self.reporter.notices, notice);
        }
        self.report_notices(ctx);
        let host = self.multiplayer.as_ref().and_then(|m| m.takes_reports()).map(String::from);
        let (view, spot) = self.session.people.mine();
        report::pointer(ctx, screen.as_ref(), view.map(|v| v.label()), || spot.map(|s| Words(&self.project).spot(s)));
        self.note_changes();
        let asked = std::mem::take(&mut self.session.report_request);
        for (action, pick, asked) in [(Action::ReportArea, true, false), (Action::Report, false, asked)] {
            if ctx.input_mut(|i| keymap::pressed(i, action)) || asked {
                self.open_report(ctx, pick);
            }
        }
        self.look(ctx, screen);
        self.pick(ctx);
        self.report_box(ctx, host);
    }

    /// Takes what is the report's out of a frame's raw input, and notes the keys in the rest. `typing`:
    /// a text field has the keyboard.
    pub(super) fn report_input(&mut self, ctx: &egui::Context, events: &mut Vec<egui::Event>, typing: bool) {
        if let Stage::Picking(picker) = &mut self.reporter.stage {
            picker.input(events);
        }
        if self.reporter.field.is_some() && ctx.memory(|m| m.focused()) == self.reporter.field {
            // Escape also takes the focus from the field, so the panels, drawn first, would take it as
            // theirs and deselect.
            let before = events.len();
            events.retain(|e| !matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. }));
            self.reporter.escaped = events.len() < before;
        } else {
            report::keys(events, typing);
        }
        let looking = matches!(self.reporter.stage, Stage::Looking(Looking { look: None, .. }));
        if looking {
            self.session.people.gather();
        }
        // What was clicked is known by its name.
        if looking || events.iter().any(|e| matches!(e, egui::Event::PointerButton { pressed: false, .. })) {
            screen::ask(ctx);
        }
    }

    fn note_changes(&mut self) {
        let transport = &self.session.transport;
        let entries = self.history.entries();
        let now = Seen {
            project: self.front,
            entries: entries.len(),
            cursor: self.history.cursor(),
            theirs: self.history.theirs().len(),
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
        } else if let Some(theirs) = self.history.theirs().last().filter(|_| now.theirs > was.theirs) {
            report::note(format!("{} took a step: {} ({} changes)", theirs.by, theirs.label, theirs.ops.len()));
        } else if now.jumps != was.jumps && (now.cursor != was.cursor || now.entries == was.entries) {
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

    /// The app as it is now, but for what is on its window.
    fn moment(&mut self, ctx: &egui::Context) -> Moment {
        let state = self.report_state(ctx);
        let project = self.audio.plugins.with_states(&self.project);
        Moment::new(state, crate::file::without_media(&project, &self.session.selection, &self.history))
    }

    /// Looks at the window, without the box; then the box opens, or to `pick`, a part of the window is
    /// picked for it first.
    pub(super) fn open_report(&mut self, ctx: &egui::Context, pick: bool) {
        match self.reporter.stage {
            Stage::Closed => {
                report::note("the report box opened");
                self.reporter.to = To::Host;
                self.reporter.error = None;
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
            Stage::Open if pick && self.reporter.sending.is_none() => {}
            _ => return,
        }
        // What is sent now pictures the next frame.
        self.reporter.stage = Stage::Looking(Looking { look: None, wait: PICTURE_WAIT, pick });
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::new(Picture)));
        ctx.request_repaint();
    }

    /// Takes the look at the window that the box or the picking waits for, and goes on to that.
    fn look(&mut self, ctx: &egui::Context, screen: Option<Screen>) {
        let shown = self.session.people.gathered();
        let Stage::Looking(looking) = &mut self.reporter.stage else { return };
        if let (Some(screen), Some(shown)) = (screen, shown) {
            looking.look = Some(Look { screen, shown, picture: None });
        }
        let picture = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { user_data, image, .. } if user_data.data.as_ref().is_some_and(|d| d.is::<Picture>()) => Some(image.clone()),
                _ => None,
            })
        });
        looking.wait -= 1;
        if picture.is_none() && looking.wait > 0 {
            return ctx.request_repaint();
        }
        let (look, pick) = (looking.look.take().map(|l| l.pictured(picture)), looking.pick);
        self.reporter.open();
        let Some(look) = look else { return };
        if self.reporter.window.is_none() {
            self.reporter.window = Some((look.overview(&self.project), look.picture.clone()));
        }
        if pick {
            match Picker::new(ctx, look) {
                Some(picker) => self.reporter.stage = Stage::Picking(picker.into()),
                None => self.reporter.error = Some("No picture of the window could be taken".into()),
            }
        }
    }

    /// Lets a part of the window be picked, and puts a picture of it into the message.
    fn pick(&mut self, ctx: &egui::Context) {
        let reporter = &mut self.reporter;
        let Stage::Picking(picker) = &mut reporter.stage else { return };
        match picker.show(ctx) {
            None => return,
            Some(Picked::Nothing) if reporter.field.is_none() => return reporter.close(),
            Some(Picked::Nothing) => {}
            Some(Picked::Area(area)) => {
                let Some(picture) = picker.look.cut(area).map(Arc::new) else { return };
                let number = reporter.shots.last().map_or(1, |(shot, _)| shot.number + 1);
                report::note(format!("screenshot {number} taken {}", screen::place(area)));
                let texture = ctx.load_texture(Shot::mark(number), picture.clone(), egui::TextureOptions::LINEAR);
                reporter.shots.push((Shot { number, picture, shows: picker.look.area(area, &self.project) }, texture));
                widgets::insert_at_caret(ctx, reporter.field, &mut reporter.message, &Shot::mark(number));
            }
        }
        reporter.open();
    }

    /// What has the keyboard, what is open and what is selected, in words.
    fn focus_state(&self) -> String {
        let (session, words) = (&self.session, Words(&self.project));
        let mut lines = vec![format!(
            "editing shortcuts go to: {}",
            match session.focus {
                Focus::Arranger => "the Arranger",
                Focus::Editor => "the Editor (or Automation)",
                Focus::Clip => "the Editor, and the Arranger what it has no use for",
                Focus::Devices => "Devices",
                Focus::Paint => "Paint",
            }
        )];
        if session.keys.on {
            lines.push(session.keys.describe());
        }
        lines.push(format!("tool: {}, grid: {} ({} in the Arranger)", session.tool.key(), session.grid.label(), session.snap().label()));
        let mut panels: Vec<_> = session.view_homes().into_iter().map(|(view, panel)| if panel == view.key() { view.label().to_string() } else { format!("{} in {panel}", view.label()) }).collect();
        panels.sort();
        lines.push(format!("layout \"{}\" shows: {}", session.layouts.current().name, panels.join(", ")));
        let shown = match (session.clip_view, session.selection.editor_clip) {
            (ClipView::Clip, Some(clip)) => words.clip(clip),
            (ClipView::Pitch, Some(clip)) => format!("the notes sung in {}", words.clip(clip)),
            _ => "the timeline".into(),
        };
        let with = [(session.show_automation, "automation"), (session.show_layers, "note layers"), (session.show_expression, "expression curves"), (session.expression_edit, "clicks edit those curves"), (session.fold, "rows folded")];
        let with: Vec<&str> = with.into_iter().filter(|(on, _)| *on).map(|(_, what)| what).collect();
        lines.push(format!("the Editor shows: {shown}, under it {:?}{}{}", session.note_lane, if with.is_empty() { "" } else { "; on: " }, with.join(", ")));
        let dialogs = [(session.show_settings, "Settings"), (session.show_audio_settings, "Audio"), (session.show_render, "Render"), (session.multiplayer.open, "Multiplayer"), (session.multiplayer.show_missing, "Missing plugins")];
        let editors = session.synth_editors.iter().map(|id| format!("the editor of {}", words.device(*id)));
        let pads = session.pad_editors.iter().map(|(id, pad)| format!("the sound of pad {pad} of {}", words.device(*id)));
        // Windows of their own, which no picture of mms's shows.
        let devices = self.project.tracks.iter().chain([&self.project.master]).flat_map(|t| &t.devices);
        let plugins = devices.filter(|d| self.audio.plugins.editor_open(d.id)).map(|d| format!("the plugin's own window of {} (in no picture here)", words.device(d.id)));
        let open: Vec<String> = dialogs.into_iter().filter(|(on, _)| *on).map(|(_, name)| name.to_string()).chain(editors).chain(pads).chain(plugins).collect();
        lines.push(format!("open windows: {}", if open.is_empty() { "none".into() } else { open.join(", ") }));
        lines.push(format!("live MIDI plays: {}", session.midi_device.map_or("the track in front".into(), |id| words.device(id))));
        let modulator = |(device, number): (crate::model::Uid, usize)| format!("modulator {number} of {}", words.device(device));
        lines.extend(session.mapping.map(|m| format!("clicks on parameters map {}", modulator(m))));
        lines.extend(session.modulator.map(|m| format!("modulator used last: {}", modulator(m))));
        lines.extend(session.key_pick.map(|id| format!("a click in the preview picks the colour of {}", words.device(id))));
        lines.extend(session.placing.map(|id| format!("the preview has the handles of {}", words.device(id))));
        lines.extend(session.slices.as_ref().map(|(clip, slices)| format!("slices picked of {}: {slices:?}", words.clip(*clip))));
        lines.push(format!("selected:\n{}", words.selection(&session.selection)));
        lines.join("\n")
    }

    /// The app's state, as agents are told it, with more of what is selected.
    pub(super) fn report_state(&mut self, ctx: &egui::Context) -> Vec<(String, String)> {
        let session = &self.session;
        let mut history = String::new();
        let (entries, theirs) = (self.history.entries(), self.history.theirs());
        let _ = writeln!(history, "at entry {} of {}", self.history.cursor(), entries.len());
        let rows = self.history.rows();
        for row in rows.iter().skip(rows.len().saturating_sub(ENTRIES)) {
            let ops = match *row {
                crate::history::Row::Mine(0) => continue,
                crate::history::Row::Mine(p) => {
                    let entry = &entries[p - 1];
                    let _ = writeln!(history, "{p} {} (after {})", entry.label, entry.parent);
                    &entry.ops
                }
                crate::history::Row::Theirs(k) => {
                    let _ = writeln!(history, "- {} (by {})", theirs[k].label, theirs[k].by);
                    &theirs[k].ops
                }
            };
            for op in ops.iter().take(OPS) {
                let _ = writeln!(history, "    {op}");
            }
            if ops.len() > OPS {
                let _ = writeln!(history, "    … {} more", ops.len() - OPS);
            }
        }
        let mut asks = vec![("get_state", json!({})), ("get_clips", json!({ "action": "list" })), ("get_song", json!({ "action": "sections" }))];
        asks.extend(["layouts", "settings", "projects", "missing_plugins"].map(|what| ("get_library", json!({ "action": what }))));
        let clips = session.selection.clips.iter().chain(&session.selection.editor_clip).collect::<std::collections::BTreeSet<_>>();
        for clip in clips.into_iter().take(4) {
            asks.extend(["notes", "layers", "slices", "markers"].map(|what| ("get_clips", json!({ "action": what, "clip": clip }))));
        }
        if let Some(track) = session.selection.track.and_then(|id| self.project.track(id)) {
            for device in &track.devices {
                asks.extend(["params", "modulators"].map(|what| ("get_device", json!({ "action": what, "device": device.id }))));
            }
        }
        let mut state = vec![
            ("What has the keyboard, what is open and what is selected".to_string(), self.focus_state()),
            (format!("The last {ENTRIES} entries of the undo history"), history),
            ("The session".into(), lines(&self.session_told(false))),
        ];
        for (tool, ask) in asks {
            // One that doesn't go with what is selected (the notes of an audio clip) is left out.
            let given = ask.as_object().cloned().unwrap_or_default();
            if let Ok((_, Reply::Now(mut answer))) = self.call_tool(ctx, tool, given, "mms") {
                // What the user is called, and where they meet others, is nothing to go wrong with.
                if let Some(settings) = answer.value.get_mut("mms").and_then(Value::as_object_mut) {
                    settings.retain(|name, _| !["name", "relay"].contains(&name.as_str()));
                }
                state.push((format!("`{tool} {ask}`"), lines(&answer.value)));
            }
        }
        state
    }

    /// `host`: whose Claude takes reports too, for a guest in a session of someone who runs a dev build.
    fn report_box(&mut self, ctx: &egui::Context, host: Option<String>) {
        let reporter = &mut self.reporter;
        if host.is_none() && reporter.to == To::Host {
            reporter.to = To::HERE;
        }
        #[cfg(feature = "report")]
        if let Some(agents) = reporter.listing.as_ref().and_then(|l| l.try_recv().ok()) {
            reporter.agents = agents;
            reporter.listing = None;
        }
        // How it went: a message for the status line once it is there, or why it isn't.
        let there = host.as_ref().map(|h| format!("Sent to Claude on {h}'s computer"));
        let sent: Option<Result<String, String>> = match &reporter.sending {
            None => None,
            Some(Sending::Away(result)) => result.try_recv().ok(),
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
                reporter.shots.clear();
                self.session.status = Some((done, Instant::now()));
            }
            Some(Err(e)) => {
                reporter.sending = None;
                reporter.error = Some(e);
            }
            None => {}
        }
        if !matches!(reporter.stage, Stage::Open) {
            return;
        }
        let sending = reporter.sending.is_some();
        let mut pick = false;
        // Before the text field takes it as a new line.
        let mut send = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        let mut open = window::dialog(ctx, report::BOX, |_| {}, |ui| {
            widgets::table(ui, |table| {
                if sending {
                    table.ui().disable();
                }
                table.title_with("What went wrong", "", |ui| {
                    pick = widgets::segment(ui, false, "Screenshot").on_hover_text(format!("Pick a part of the window to show here ({}, also with this closed)", keymap::text(Action::ReportArea))).clicked();
                });
                let pictures: Vec<_> = reporter.shots.iter().map(|(shot, picture)| widgets::Pictured { mark: Shot::mark(shot.number), picture }).collect();
                let field = table.pictured_text(&mut reporter.message, &pictures);
                reporter.field = Some(field.id);
                let mut choices: Vec<(To, String)> = host.iter().map(|h| (To::Host, format!("Claude on {h}'s computer"))).collect();
                #[cfg(feature = "report")]
                {
                    choices.push((To::HERE, if host.is_some() { "New session here" } else { "New session" }.into()));
                    choices.extend(reporter.agents.iter().map(|a| (To::Here(Some(a.id.clone())), if a.running { format!("{} (a copy)", a.name) } else { a.name.clone() })));
                }
                #[cfg(not(feature = "report"))]
                choices.push((To::HERE, server::name()));
                if cfg!(feature = "report") || host.is_some() {
                    let to = reporter.to.clone();
                    table.row("To", |ui| widgets::Dropdown::new("report_to").show_value(ui, &mut reporter.to, choices));
                    reporter.opened |= reporter.to != to;
                } else {
                    table.text("To", choices.remove(0).1);
                }
                if std::mem::take(&mut reporter.opened) {
                    field.request_focus();
                }
                table.note(reporter.to.says());
                if let Some(error) = &reporter.error {
                    table.warning(error);
                }
                let label = if sending { "Sending…" } else { "Send (Cmd+Enter)" };
                send |= table.button(label, !reporter.message.trim().is_empty()).clicked();
            });
        });
        open &= !std::mem::take(&mut reporter.escaped);
        if pick {
            self.open_report(ctx, true);
        } else if send && !sending && !reporter.message.trim().is_empty() {
            let mut moment = self.moment(ctx);
            let reporter = &mut self.reporter;
            moment.window = reporter.window.clone();
            moment.shots = reporter.shots();
            reporter.error = None;
            let (waker, message) = (self.waker.clone(), reporter.message.trim().to_string());
            match &reporter.to {
                To::Host => {
                    let (tx, packed) = channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(Box::new(moment.packed(&message)));
                        waker();
                    });
                    reporter.sending = Some(Sending::Packing(packed));
                }
                #[cfg(feature = "report")]
                To::Here(to) => {
                    let (tx, result) = channel();
                    let (to, notices, url) = (to.clone(), reporter.notices.clone(), self.session.agents.get().url());
                    std::thread::spawn(move || {
                        let sent = claude::send(&claude::Report::Here { message, moment: moment.into() }, to.as_deref(), url.as_deref());
                        let session = sent.as_ref().ok().cloned();
                        let _ = tx.send(sent.map(|session| format!("Sent to Claude: session {session}")));
                        waker();
                        let Some(short) = session else { return };
                        claude::watch(&short, |name, halt| {
                            add_notice(&notices, halted(&short, name, halt));
                            waker();
                        });
                    });
                    reporter.sending = Some(Sending::Away(result));
                }
                #[cfg(not(feature = "report"))]
                To::Makers => {
                    let (tx, result) = channel();
                    std::thread::spawn(move || {
                        let sent = server::send(&moment.packed(&message));
                        let _ = tx.send(sent.map(|id| format!("Thank you, the report is there: {id}")));
                        waker();
                    });
                    reporter.sending = Some(Sending::Away(result));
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
            let here = Arc::new(self.moment(ctx));
            let (busy, notices, waker, url) = (self.reporter.guests.clone(), self.reporter.notices.clone(), self.waker.clone(), self.session.agents.get().url());
            std::thread::spawn(move || {
                let _busy = busy;
                let about = report.message.split_whitespace().take(12).collect::<Vec<_>>().join(" ");
                let sent = claude::send(&claude::Report::Guest { from, project, others, report, here }, None, url.as_deref());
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
                    widgets::table(ui, |table| {
                        open = !window::header(table, &notice.title, None, |_| {});
                        table.paragraph(&notice.text);
                        if let Some(attach) = &notice.attach
                            && table.button(&format!("Copy \"{attach}\""), true).on_hover_text("Run it in a terminal to read the answer").clicked()
                        {
                            table.ui().ctx().copy_text(attach.clone());
                        }
                    });
                });
            up += shown.map_or(0.0, |s| s.response.rect.height() + NOTICE_GAP);
            open
        });
    }

    /// Opens the box for an agent, `message` written in it.
    pub(super) fn report_with(&mut self, ctx: &egui::Context, message: String) {
        if !message.is_empty() {
            self.reporter.message = message;
        }
        self.open_report(ctx, false);
    }
}
