//! What agents can do with mms: every tool with the actions it has, what they take and the code that
//! does it (see `crate::mcp::tool`). A tool is in the file that is about its part of mms.
//!
//! To add an action, add it to its tool's list: the schema agents get, the check of what they pass
//! and the README come from there. (The README's list is written by the test `readme_lists_the_tools`
//! when it is run with `MMS_WRITE_README=1`.)

mod arrange;
mod files;
mod look;
mod notes;
mod play;
mod sound;
mod window;
#[cfg(test)]
mod tests;

use eframe::egui::{self, ColorImage};
use serde_json::{Map, Value, json};

use super::{App, commands};
use crate::mcp::server;
use crate::mcp::tool::{Action, Answer, Args, Effect, Kind, Param, Tool, noted};
use crate::model::Uid;

/// In the order agents get them in: what tells them about the project first.
pub static TOOLS: &[&Tool<Run>] = &[
    &look::STATE,
    &look::CLIPS,
    &look::DEVICE,
    &look::SONG,
    &look::LIBRARY,
    &look::SCREENSHOT,
    &play::TRANSPORT,
    &arrange::SONG,
    &arrange::TRACKS,
    &arrange::CLIPS,
    &arrange::RANGE,
    &arrange::SLICES,
    &arrange::TIMING,
    &arrange::EDIT,
    &arrange::AUTOMATION,
    &notes::NOTES,
    &notes::LAYERS,
    &sound::DEVICES,
    &sound::PRESETS,
    &sound::MODULATORS,
    &sound::PATTERN,
    &sound::KIT,
    &sound::SAMPLER,
    &sound::CONTENT,
    &play::LAUNCHER,
    &play::MIDI,
    &play::PREVIEW,
    &files::PROJECT,
    &files::RENDER,
    &files::PLUGINS,
    &files::MULTIPLAYER,
    &window::PAINT,
    &window::VIEW,
    &window::PANELS,
    &window::METERS,
    &window::SETTINGS,
    &window::INPUT,
];

/// What agents are told of mms as a whole.
pub const ABOUT: &str = "\
mms is a digital audio workstation with video. These tools work the app that is open on this computer, in front of its user: what you do they see and hear at once, and can take back with Undo.
- Start with get_state: it has the ids of the tracks and devices. get_clips has those of the clips. Everything is called by its id, which stays the same; ids are never reused.
- Time is in beats from 0, the start of the song. In a clip's content (its notes, slices and markers) it is in beats of the content.
- A device's parameters go from 0 to 1; get_device says what each value means.
- In what a tool gives, what is off, empty or none is left out.
- An edit is one step of the undo history (edit with undo). Files are given by their whole path.
- screenshot shows the window, for what no tool tells.";

/// What an action does.
#[derive(Clone, Copy)]
pub enum Run {
    Does(fn(&mut App, &egui::Context, &Args) -> Result<Reply, String>),
    /// What the socket's command of these words does, for as long as there is the socket. `{clip}` in
    /// it is what the action was given as `clip`: a list as so many words, and nothing if it wasn't
    /// given. `{#track}` is the index of the track with that id, and `{~track}` that or `master`.
    /// `{on=word}` is that word if `on` is true, and `{target}` what `TARGET` and what goes with it are of.
    Says(&'static str, Gives),
}

/// What a socket command's reply is, and is called in the answer.
#[derive(Clone, Copy)]
pub enum Gives {
    Nothing,
    Text(&'static str),
    Number(&'static str),
    Numbers(&'static str),
    /// `on` or `off`.
    Flag(&'static str),
    /// The index of a track, or of several, given as their ids.
    Track(&'static str),
    Tracks(&'static str),
}

/// Makes an answer of the window's picture, off the thread that draws.
type Look = Box<dyn FnOnce(&ColorImage) -> Result<Answer, String> + Send>;

pub enum Reply {
    Now(Answer),
    Look(Look),
    Input(Vec<(egui::Modifiers, Vec<egui::Event>)>),
}

impl From<Value> for Reply {
    fn from(value: Value) -> Self {
        Self::Now(value.into())
    }
}

/// An action that tells something and changes nothing.
const fn reads(name: &'static str, about: &'static str, takes: &'static [Param], run: Run) -> Action<Run> {
    Action { name, about, takes, effect: Effect::Reads, run }
}

const fn changes(name: &'static str, about: &'static str, takes: &'static [Param], run: Run) -> Action<Run> {
    Action { name, about, takes, effect: Effect::Changes, run }
}

/// An action after which something may be gone that Undo doesn't bring back.
const fn loses(name: &'static str, about: &'static str, takes: &'static [Param], run: Run) -> Action<Run> {
    Action { name, about, takes, effect: Effect::Loses, run }
}

const TRACK: Param = Param::new("track", Kind::Id, "A track's id").needed();
const TRACKS: Param = Param::new("tracks", Kind::List(&Kind::Id), "The ids of tracks").needed();
/// The master track too.
const LANE_TRACK: Param = Param::new("track", Kind::Id, "A track's id, or the master track's").needed();
const CLIP: Param = Param::new("clip", Kind::Id, "A clip's id").needed();
const CLIPS: Param = Param::new("clips", Kind::List(&Kind::Id), "The ids of clips").needed();
const DEVICE: Param = Param::new("device", Kind::Id, "A device's id").needed();
const ON: Param = Param::new("on", Kind::Flag, "On (true) or off (false)");
const PATH: Param = Param::new("path", Kind::Text, "A file's whole path").needed();
const FOLDER: Param = Param::new("path", Kind::Text, "A folder's whole path").needed();
const BEAT: Param = Param::new("beat", Kind::from_zero("beats"), "Where in the song").needed();
const START: Param = Param::new("start", Kind::from_zero("beats"), "Where it starts").needed();
const END: Param = Param::new("end", Kind::from_zero("beats"), "Where it ends").needed();
const LENGTH: Param = Param::new("length", Kind::from_zero("beats"), "How long it is").needed();
/// What automation, a modulator or a reading is of.
const TARGET: Param = Param::new("target", Kind::Choice(|| vec!["volume", "pan", "send", "param"]), "What of the track: its volume, its pan, how much of it goes to `target_return`, or `param` of `target_device`").needed();
const TARGET_RETURN: Param = Param::new("target_return", Kind::Id, "With target send: the return's id");
const TARGET_DEVICE: Param = Param::new("target_device", Kind::Id, "With target param: the id of the device it is of");
const PARAM: Param = Param::new("param", Kind::INDEX, "A parameter's index in its device, as get_device tells it");

/// Leaves out what says nothing: null, false, and empty text and lists.
fn told(value: Value) -> Value {
    let says = |v: &Value| match v {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        _ => true,
    };
    match value {
        Value::Object(o) => o.into_iter().map(|(k, v)| (k, told(v))).filter(|(_, v)| says(v)).collect::<Map<_, _>>().into(),
        Value::Array(a) => a.into_iter().map(told).collect(),
        v => v,
    }
}

/// A number as short as it is exact enough to be read, not as the float it happens to be.
fn round(value: impl Into<f64>) -> f64 {
    let value = value.into();
    (value * 1e4).round() / 1e4
}

impl App {
    /// Has the server run or not, as the settings say, and keeps the port it found.
    fn keep_server(&mut self) {
        let agents = crate::config::settings().agents;
        if !agents.on {
            if self.server.take().is_some() {
                *self.session.agents.get() = Default::default();
            }
            return;
        }
        if self.server.is_none() {
            let key = if agents.key.is_empty() { server::new_key() } else { agents.key };
            crate::config::edit_settings(|c| c.agents.key.clone_from(&key));
            let setup = server::Setup { port: agents.port, key, tools: server::listed(TOOLS), about: ABOUT.into() };
            self.server = Some(server::Server::start(setup, self.session.agents.clone(), self.waker.clone()));
            return;
        }
        let (state, used) = {
            let status = self.session.agents.get();
            (status.state.clone(), !status.seen.is_empty())
        };
        match state {
            // The other mms keeps the port agents were told.
            server::State::On(_, server::Found::Aside) => {}
            server::State::On(at, found) => crate::config::edit_settings(|c| {
                let moved = found == server::Found::Moved && c.agents.port != Some(at.port);
                if moved {
                    self.session.status = Some(("Agents have to be told a new address: see Settings → Agents".into(), std::time::Instant::now()));
                }
                c.agents.port = Some(at.port);
                c.agents.moved = (c.agents.moved || moved) && !used;
            }),
            _ => {}
        }
    }

    /// Answers what agents asked for since the last frame, and has the server run as the settings say.
    pub(super) fn serve_agents(&mut self, ctx: &egui::Context) {
        self.keep_server();
        let calls = self.server.as_ref().map(|s| s.calls()).unwrap_or_default();
        for call in calls.into_iter().filter(|c| c.wanted()) {
            match self.call_tool(ctx, &call.tool, call.given.clone(), &call.by) {
                Ok(Reply::Now(answer)) => call.answer(Ok(answer)),
                Ok(Reply::Look(look)) => {
                    // Turning it into a PNG takes too long for the thread that draws.
                    self.looks.push(Box::new(move |image| drop(std::thread::spawn(move || call.answer(look(&image))))));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                    ctx.request_repaint();
                }
                Ok(Reply::Input(batches)) => {
                    self.input_queue.extend(batches);
                    self.input_done.push(Box::new(move || call.answer(Ok(json!({ "done": true }).into()))));
                    ctx.request_repaint();
                }
                Err(e) => call.answer(Err(e)),
            }
        }
    }

    pub(super) fn call_tool(&mut self, ctx: &egui::Context, name: &str, given: Map<String, Value>, by: &str) -> Result<Reply, String> {
        let tool = TOOLS.iter().find(|t| t.name == name).ok_or_else(|| format!("no tool {name}"))?;
        let (action, args) = tool.check(given)?;
        if action.effect != Effect::Reads {
            crate::report::note(format!("{by}, an agent: {}", noted(tool, action, &args)));
        }
        match action.run {
            Run::Does(run) => run(self, ctx, &args),
            Run::Says(words, gives) => self.say(ctx, &self.words(words, &args)?, gives),
        }
    }

    /// Has the socket's command `words` done.
    fn say(&mut self, ctx: &egui::Context, words: &[String], gives: Gives) -> Result<Reply, String> {
        match self.run(ctx, &words[0], words)? {
            commands::Reply::Now(text) => {
                let text = text.strip_prefix("ok").unwrap_or(&text).trim_start_matches('\n');
                Ok(self.given(text, gives)?.into())
            }
            commands::Reply::Input(batches) => Ok(Reply::Input(batches)),
            commands::Reply::Screenshot(_) => Err("no picture here".into()),
        }
    }

    fn words(&self, template: &str, args: &Args) -> Result<Vec<String>, String> {
        let mut words = Vec::new();
        for word in template.split_whitespace() {
            let Some((before, name)) = word.split_once('{').and_then(|(before, rest)| Some((before, rest.strip_suffix('}')?))) else {
                words.push(word.to_string());
                continue;
            };
            if let Some((name, said)) = name.split_once('=') {
                words.extend(args.on(name).then(|| said.to_string()));
                continue;
            }
            if name == TARGET.name {
                match args.need::<String>(name)?.as_str() {
                    "send" => words.extend(["send".into(), self.track_word(args.raw(TARGET_RETURN.name).unwrap_or(&Value::Null), false)?]),
                    "param" => words.extend([args.need::<u64>(TARGET_DEVICE.name)?.to_string(), args.need::<u64>(PARAM.name)?.to_string()]),
                    other => words.push(other.to_string()),
                }
                continue;
            }
            let (track, name) = match name.strip_prefix(['#', '~']) {
                Some(rest) => (Some(name.starts_with('~')), rest),
                None => (None, name),
            };
            let Some(value) = args.raw(name) else { continue };
            let word = |value: &Value| match (track, value) {
                (Some(master), id) => self.track_word(id, master),
                (None, Value::Bool(on)) => Ok(if *on { "on" } else { "off" }.to_string()),
                (None, Value::String(text)) => Ok(text.clone()),
                (None, value) => Ok(value.to_string()),
            };
            let said = match value {
                Value::Array(items) => items.iter().map(word).collect::<Result<Vec<_>, _>>()?,
                value => vec![word(value)?],
            };
            if before.is_empty() {
                words.extend(said);
            } else {
                words.push(format!("{before}{}", said.join(",")));
            }
        }
        Ok(words)
    }

    /// The track `id` as the socket's commands call it.
    fn track_word(&self, id: &Value, master: bool) -> Result<String, String> {
        let id = Uid(id.as_u64().unwrap_or(u64::MAX));
        if master && id == self.project.master.id {
            return Ok("master".into());
        }
        self.project.track_index(id).map(|i| i.to_string()).ok_or_else(|| {
            let why = if id == self.project.master.id { ": that is the master track, which this can't be done to" } else { " (get_state lists them)" };
            format!("no track {}{why}", id.0)
        })
    }

    fn given(&self, text: &str, gives: Gives) -> Result<Value, String> {
        let number = |word: &str| -> Result<Value, String> {
            word.parse::<u64>().map(Value::from).or_else(|_| word.parse::<f64>().map(Value::from)).map_err(|_| format!("done, but it says {word} where a number was expected"))
        };
        Ok(match gives {
            Gives::Nothing => json!({ "done": true }),
            Gives::Text(name) => json!({ name: text }),
            Gives::Number(name) => json!({ name: number(text)? }),
            Gives::Numbers(name) => json!({ name: text.split_whitespace().map(number).collect::<Result<Vec<_>, _>>()? }),
            Gives::Flag(name) => json!({ name: text == "on" }),
            Gives::Track(name) | Gives::Tracks(name) => {
                let ids: Vec<u64> = text.split_whitespace().filter_map(|i| Some(self.project.tracks.get(i.parse::<usize>().ok()?)?.id.0)).collect();
                if matches!(gives, Gives::Track(_)) { json!({ name: ids.first() }) } else { json!({ name: ids }) }
            }
        })
    }

    /// The device with that id, and its track: the master's too.
    fn device_at(&self, args: &Args) -> Result<(&crate::model::Track, &crate::model::Device), String> {
        let id = Uid(args.need("device")?);
        let tracks = self.project.tracks.iter().chain(std::iter::once(&self.project.master));
        tracks.into_iter().find_map(|t| Some((t, t.devices.iter().find(|d| d.id == id)?))).ok_or_else(|| format!("no device {} (get_state lists them)", id.0))
    }

    fn clip_at(&self, args: &Args) -> Result<&crate::model::Clip, String> {
        let id = Uid(args.need("clip")?);
        self.project.clip(id).ok_or_else(|| format!("no clip {} (get_clips lists them)", id.0))
    }
}
