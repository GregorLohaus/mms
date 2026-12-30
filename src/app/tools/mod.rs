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

use std::path::PathBuf;

use eframe::egui::{self, ColorImage};
use serde_json::{Map, Value, json};

use super::App;
use crate::mcp::server;
use crate::mcp::tool::{Action, Answer, Args, Effect, Kind, Param, Tool, noted};
use crate::model::{AudioSource, AutomationPoint, AutomationShape, Clip, ClipContent, Device, MidiData, ParamTarget, Track, Uid};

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
    &arrange::PITCH,
    &arrange::EDIT,
    &arrange::AUTOMATION,
    &notes::NOTES,
    &notes::LAYERS,
    &sound::DEVICES,
    &sound::PRESETS,
    &sound::MODULATORS,
    &sound::PATTERN,
    &sound::SCRIPT,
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

/// Does what an action says, and answers.
pub type Run = fn(&mut App, &egui::Context, &Args) -> Did;
type Did = Result<Reply, String>;

/// Makes an answer of the window's picture, off the thread that draws.
type Look = Box<dyn FnOnce(&ColorImage) -> Result<Answer, String> + Send>;

pub enum Reply {
    Now(Answer),
    Look(Look),
    Input(Vec<(egui::Modifiers, Vec<egui::Event>)>),
    /// The device's id, once the plugin it is of is loaded and in its place.
    Landed(Uid),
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
const ANY_TRACK: Param = Param::new("track", Kind::Id, "A track's id, or the master track's").needed();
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

/// The answer of what has nothing to tell.
fn done() -> Did {
    Ok(json!({ "done": true }).into())
}

/// For what changes only what is given: that any of `params` is.
fn something(args: &Args, params: &[Param]) -> Result<(), String> {
    params.iter().any(|p| args.raw(p.name).is_some()).then_some(()).ok_or_else(|| "nothing to set was given".into())
}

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

    /// Has the server run as the settings say, and does what agents asked for since the last frame.
    pub(super) fn serve_agents(&mut self, ctx: &egui::Context) {
        self.keep_server();
        self.answer_waiting(ctx);
        self.asked.extend(self.server.as_ref().map(|s| s.calls()).unwrap_or_default());
        while let Some(call) = self.asked.pop_front() {
            if !call.wanted() {
                continue;
            }
            let done = self.call_tool(ctx, &call.tool, call.given.clone(), &call.by);
            let changes = !matches!(done, Ok((Effect::Reads, _)));
            match done.map(|(_, reply)| reply) {
                Ok(Reply::Now(answer)) => call.answer(Ok(answer)),
                Ok(Reply::Look(look)) => {
                    // Turning it into a PNG takes too long for the thread that draws.
                    self.looks.push(Box::new(move |image| drop(std::thread::spawn(move || call.answer(look(&image))))));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                }
                Ok(Reply::Input(batches)) => {
                    self.input_queue.extend(batches);
                    self.input_done.push(Box::new(move || call.answer(Ok(json!({ "done": true }).into()))));
                }
                Ok(Reply::Landed(id)) => self.landing.push((id, call)),
                Err(e) => call.answer(Err(e)),
            }
            // At the end of the frame what was changed becomes a step to undo, one for each call.
            if changes {
                break;
            }
        }
        if !self.asked.is_empty() || !self.looks.is_empty() || !self.input_queue.is_empty() {
            ctx.request_repaint();
        }
    }

    /// Puts the next plugin that has loaded in its place, and answers the agent that asked for it. Whether there
    /// was one.
    pub(super) fn land_plugin(&mut self) -> bool {
        // Someone did without it, or left its project.
        let arriving = &self.session.arriving;
        for (_, call) in self.landing.extract_if(.., |(id, _)| !arriving.iter().any(|a| a.id == *id)) {
            call.answer(Err("it isn't wanted any more".into()));
        }
        let Some((id, done)) = crate::ui::devices::land(&mut self.project, &mut self.session, &mut self.audio.plugins) else { return false };
        match self.landing.iter().position(|(device, _)| *device == id).map(|i| self.landing.remove(i).1) {
            Some(call) => call.answer(done.map(|()| json!({ "device": id.0 }).into())),
            None => self.session.plugin_error = done.err().or(self.session.plugin_error.take()),
        }
        true
    }

    /// Answers those that waited for a picture of the window or for what they clicked and typed.
    fn answer_waiting(&mut self, ctx: &egui::Context) {
        if self.input_queue.is_empty() {
            self.input_done.drain(..).for_each(|done| done());
        }
        let picture = ctx.input(|i| i.raw.events.iter().rev().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
        if let Some(image) = picture {
            self.looks.drain(..).for_each(|look| look(image.clone()));
        }
    }

    /// Does what a tool is called for, and says whether that may have changed something.
    pub(super) fn call_tool(&mut self, ctx: &egui::Context, name: &str, given: Map<String, Value>, by: &str) -> Result<(Effect, Reply), String> {
        let tool = TOOLS.iter().find(|t| t.name == name).ok_or_else(|| format!("no tool {name}"))?;
        let (action, args) = tool.check(given)?;
        if action.effect != Effect::Reads {
            crate::report::note(format!("{by}, an agent: {}", noted(tool, action, &args)));
            // Each call is a step of its own.
            self.settle_preset();
        }
        Ok((action.effect, (action.run)(self, ctx, &args)?))
    }

    /// Calls the step of the undo history that what was done becomes `name`, rather than by what it
    /// changed.
    fn step(&mut self, name: impl Into<String>) {
        self.session.action_label = Some(name.into());
    }

    /// The same, for what has nothing to tell.
    fn did(&mut self, name: impl Into<String>) -> Did {
        self.step(name);
        done()
    }

    /// Where among the tracks the one with that id is.
    fn track_index(&self, id: Uid) -> Result<usize, String> {
        self.project.track_index(id).ok_or_else(|| {
            let why = if id == self.project.master.id { ": that is the master track, which this can't be done to" } else { " (get_state lists them)" };
            format!("no track {}{why}", id.0)
        })
    }

    /// Where among the tracks the one is that `param` says.
    fn track_at(&self, args: &Args, param: &str) -> Result<usize, String> {
        self.track_index(args.need(param)?)
    }

    fn group_at(&self, args: &Args) -> Result<Uid, String> {
        let track = &self.project.tracks[self.track_at(args, TRACK.name)?];
        if track.group { Ok(track.id) } else { Err(format!("\"{}\" is no group", track.name)) }
    }

    /// The tracks given, which there are.
    fn tracks_at(&self, args: &Args) -> Result<Vec<Uid>, String> {
        let ids: Vec<Uid> = args.need(TRACKS.name)?;
        ids.iter().try_for_each(|id| self.track_index(*id).map(drop))?;
        Ok(ids)
    }

    /// The track given, which can be the master.
    fn any_track(&self, args: &Args) -> Result<&Track, String> {
        let id: Uid = args.need(TRACK.name)?;
        self.project.track(id).ok_or_else(|| format!("no track {} (get_state lists them)", id.0))
    }

    fn any_track_mut(&mut self, args: &Args) -> Result<&mut Track, String> {
        let id = self.any_track(args)?.id;
        self.project.track_mut(id).ok_or_else(|| "no such track".into())
    }

    /// The device with that id, and its track: the master's too.
    fn device_at(&self, args: &Args) -> Result<(&Track, &Device), String> {
        self.find_device(args.need(DEVICE.name)?)
    }

    fn find_device(&self, id: Uid) -> Result<(&Track, &Device), String> {
        let tracks = self.project.tracks.iter().chain(std::iter::once(&self.project.master));
        tracks.into_iter().find_map(|t| Some((t, t.devices.iter().find(|d| d.id == id)?))).ok_or_else(|| format!("no device {} (get_state lists them)", id.0))
    }

    fn device_mut(&mut self, args: &Args) -> Result<&mut Device, String> {
        let (track, device) = self.device_at(args)?;
        let (track, id) = (track.id, device.id);
        self.project.track_mut(track).and_then(|t| t.devices.iter_mut().find(|d| d.id == id)).ok_or_else(|| "no such device".into())
    }

    /// The device given as the ids of its track, which can be the master, and its own, for what is
    /// done to it there.
    fn device_place(&self, args: &Args) -> Result<(Uid, Uid), String> {
        let (track, device) = self.device_at(args)?;
        Ok((track.id, device.id))
    }

    /// The same for a device that has to be mms's own `name`.
    fn own_device(&self, args: &Args, name: &str) -> Result<(Uid, Uid), String> {
        let (_, device) = self.device_at(args)?;
        if device.name != name || device.plugin.is_some() {
            return Err(format!("device {} is no {name} but {}", device.id.0, device.name));
        }
        self.device_place(args)
    }

    fn clip_at(&self, args: &Args) -> Result<&Clip, String> {
        let id: Uid = args.need(CLIP.name)?;
        self.project.clip(id).ok_or_else(|| format!("no clip {} (get_clips lists them)", id.0))
    }

    fn clip_mut(&mut self, args: &Args) -> Result<&mut Clip, String> {
        let id = self.clip_at(args)?.id;
        self.project.clip_mut(id).ok_or_else(|| "no such clip".into())
    }

    /// The file of the audio or video clip given.
    fn media_at(&self, args: &Args) -> Result<PathBuf, String> {
        match &self.clip_at(args)?.content {
            ClipContent::Audio(m) | ClipContent::Video(m) => m.path.clone().ok_or_else(|| "the clip has no file".into()),
            _ => Err("not an audio or video clip".into()),
        }
    }

    /// The clips given, which there are.
    fn clips_at(&self, args: &Args) -> Result<Vec<Uid>, String> {
        let ids: Vec<Uid> = args.need(CLIPS.name)?;
        ids.iter().try_for_each(|id| self.project.locate_clip(*id).map(drop).ok_or_else(|| format!("no clip {} (get_clips lists them)", id.0)))?;
        Ok(ids)
    }

    /// The notes, takes, slices and layers of the MIDI clip given.
    fn midi_mut(&mut self, args: &Args) -> Result<&mut MidiData, String> {
        look::midi(self.clip_at(args)?)?;
        match &mut self.clip_mut(args)?.content {
            ClipContent::Midi(m) => Ok(m),
            _ => Err("not a MIDI clip".into()),
        }
    }

    /// The parameter that `TARGET` and what goes with it say.
    fn target(&self, args: &Args) -> Result<ParamTarget, String> {
        Ok(match args.need::<String>(TARGET.name)?.as_str() {
            "volume" => ParamTarget::Volume,
            "pan" => ParamTarget::Pan,
            "send" => ParamTarget::Send(self.return_at(args, TARGET_RETURN.name)?),
            _ => {
                let (_, device) = self.find_device(args.need(TARGET_DEVICE.name)?)?;
                let param = args.need(PARAM.name)?;
                device.params.get(param).ok_or_else(|| no_param(device, param))?;
                ParamTarget::Device { device: device.id, param }
            }
        })
    }

    /// The same for what is to move by itself, which not every parameter can. It is one of `track`.
    fn moving_target(&self, args: &Args, track: &Track) -> Result<ParamTarget, String> {
        let target = self.target(args)?;
        match target {
            ParamTarget::Send(_) if !track.automatable(target) => Err(NO_SEND.into()),
            _ if !track.automatable(target) => Err("the lookahead sets how late the device is, so it can't be automated or modulated".into()),
            _ if track.param(target).is_none() => Err("that device is on another track".into()),
            _ => Ok(target),
        }
    }

    /// The return that `param` says.
    fn return_at(&self, args: &Args, param: &str) -> Result<Uid, String> {
        let track = &self.project.tracks[self.track_at(args, param)?];
        if track.is_return { Ok(track.id) } else { Err(format!("\"{}\" is no return", track.name)) }
    }

    /// What sound is taken from, by its key.
    fn source(&self, key: &str) -> Result<AudioSource, String> {
        let source = AudioSource::from_key(key).filter(|s| self.project.source_track(*s).is_some());
        source.ok_or_else(|| format!("there is no {key} to take sound from (get_library audio_sources lists what there is)"))
    }
}

/// Why a track has no send for a return.
const NO_SEND: &str = "what that track sends there would come back to it";

/// Why there is nothing to tell of a file yet.
const ANALYSING: &str = "still analysing the file: ask again in a moment";

const SUNG: Param = Param::new("syllables", Kind::Flag, "A voice's syllables instead");

/// The hits in a clip's file, in seconds, or the syllables where those are asked for.
fn hits_of(app: &mut App, args: &Args) -> Result<std::sync::Arc<Vec<f64>>, String> {
    let path = app.media_at(args)?;
    let found = if args.on("syllables") { app.video.voice(&path).map(|voice| voice.plain().into()) } else { app.video.transients(&path) };
    Ok(found.ok_or(ANALYSING)?)
}

fn no_param(device: &Device, param: usize) -> String {
    format!("{} has no parameter {param} (get_device params lists them)", device.name)
}

/// What is changed of a point of a curve: what isn't given stays.
fn edit_point(point: &mut AutomationPoint, args: &Args) -> Result<(), String> {
    use arrange::{HANDLES, POINT_BEAT, POINT_VALUE, SHAPE, TENSION};
    something(args, &[POINT_BEAT, POINT_VALUE, SHAPE, TENSION, HANDLES])?;
    point.beat = args.get(POINT_BEAT.name).unwrap_or(point.beat);
    point.value = args.get(POINT_VALUE.name).unwrap_or(point.value);
    point.tension = args.get(TENSION.name).unwrap_or(point.tension);
    if let Some(shape) = args.get::<String>(SHAPE.name) {
        point.shape = AutomationShape::from_key(&shape).ok_or_else(|| format!("no shape {shape}"))?;
    }
    if let Some([x1, y1, x2, y2]) = args.get::<[f32; 4]>(HANDLES.name) {
        point.handles = [[x1.clamp(0.0, 1.0), y1], [x2.clamp(0.0, 1.0), y2]];
    }
    Ok(())
}

/// The point that is added to a curve.
fn new_point(args: &Args) -> Result<AutomationPoint, String> {
    Ok(AutomationPoint::new(args.need(BEAT.name)?, args.need("value")?))
}

/// The point of a curve that is given.
fn point_mut<'a>(points: &'a mut [AutomationPoint], args: &Args) -> Result<&'a mut AutomationPoint, String> {
    let at: usize = args.need("point")?;
    points.get_mut(at).ok_or_else(|| format!("no point {at}"))
}

fn remove_point(points: &mut Vec<AutomationPoint>, args: &Args) -> Result<(), String> {
    point_mut(points, args)?;
    points.remove(args.need("point")?);
    Ok(())
}
