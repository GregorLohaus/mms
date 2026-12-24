//! What agents are told: the state of the app, the clips, devices and song, what there is to use, and
//! a picture of the window. Nothing here changes anything.

use std::path::Path;

use eframe::egui::{self, Color32, ColorImage};
use serde_json::{Value, json};

use super::{App, BEAT, CLIP, Gives, LANE_TRACK, PARAM, Reply, Run, TARGET, TARGET_DEVICE, TARGET_RETURN, reads, round, told};
use crate::mcp::tool::{Answer, Args, Kind, Param, Tool};
use crate::model::pattern::note_name;
use crate::model::{AutomationPoint, AutomationShape, Clip, ClipContent, Device, DeviceKind, ExpressionKind, ModSource, Note, Outlet, PluginFormat, Track, Uid, WarpMarker};

type Told = Result<Reply, String>;

pub static STATE: Tool<Run> = Tool {
    name: "get_state",
    title: "State of the project",
    about: "Tells how mms is now: the project and its tracks with their devices, the transport, what is selected and open, the audio engine, exports that run and what mms last said.",
    open: false,
    actions: &[reads("", "", &[], Run::Does(state))],
};

const IN_TRACK: Param = Param { needed: false, about: "Only the clips of the track with this id", ..super::TRACK };

pub static CLIPS: Tool<Run> = Tool {
    name: "get_clips",
    title: "Clips",
    about: "Tells of the clips in the arrangement: all of them, or all there is in one.",
    open: false,
    actions: &[
        reads("list", "every clip, with where it is and what it holds", &[IN_TRACK], Run::Does(clips)),
        reads("notes", "a MIDI clip's notes as they are drawn", &[CLIP], Run::Does(notes)),
        reads("played", "what a MIDI clip plays, in song beats: its notes as its takes, slices, layers and loop have them", &[CLIP], Run::Does(played)),
        reads("layers", "a MIDI clip's layers of note effects", &[CLIP], Run::Does(layers)),
        reads("slices", "the slices a clip is made of", &[CLIP], Run::Does(slices)),
        reads("takes", "the takes recorded in a clip, and which plays when", &[CLIP], Run::Does(takes)),
        reads("markers", "how a clip is stretched, and its stretch markers", &[CLIP], Run::Does(markers)),
        reads("transients", "where the hits in its file are, in seconds", &[CLIP], Run::Does(transients)),
        reads("beat_grid", "the tempo and beats found in its file, in seconds", &[CLIP], Run::Does(beat_grid)),
        reads("flow", "how far a video clip's frames made for slow motion are", &[CLIP], Run::Says("flow {clip}", Gives::Text("flow"))),
        reads("frames", "the drawn frames of an animation clip", &[CLIP], Run::Does(frames)),
    ],
};

pub static DEVICE: Tool<Run> = Tool {
    name: "get_device",
    title: "A device",
    about: "Tells of one device of a track, by its id.",
    open: false,
    actions: &[
        reads("params", "its parameters: each one's index, value from 0 to 1, and what that means", &[super::DEVICE, FIND], Run::Does(params)),
        reads("modulators", "its modulators, their curves and what they move", &[super::DEVICE], Run::Does(modulators)),
        reads("presets", "the presets there are for it, and the one it is on", &[super::DEVICE], Run::Does(presets)),
        reads("outputs", "what a device with several outputs has on each", &[super::DEVICE], Run::Does(outputs)),
        reads("pattern", "the steps of an Acid Synth or an Arpeggiator", &[super::DEVICE], Run::Does(pattern)),
        reads("kit", "the Drum Machine's pads and patterns", &[super::DEVICE], Run::Does(kit)),
        reads("zones", "the Sampler's zones and the slices of its loop", &[super::DEVICE], Run::Says("sampler {device} list", Gives::Text("sampler"))),
        reads("cycle", "the Time device's cycle", &[super::DEVICE], Run::Does(cycle)),
        reads("inputs", "the pictures an OFX effect takes, and its settings that aren't numbers", &[super::DEVICE], Run::Does(inputs)),
    ],
};

const FIND: Param = Param::new("find", Kind::Text, "Only those with this in their name");
const AT: Param = Param { needed: false, about: "Where in the song; else at the playhead", ..BEAT };
const ENTRY: Param = Param::new("entry", Kind::count(1, i64::MAX), "Only this one of one's own steps, with all that it did");

pub static SONG: Tool<Run> = Tool {
    name: "get_song",
    title: "The song",
    about: "Tells of what goes through the whole song, and of what is heard of it.",
    open: false,
    actions: &[
        reads("sections", "the song's sections: each one's time signature, swing and scale", &[], Run::Does(sections)),
        reads("automation", "a track's automation lanes with their points", &[LANE_TRACK], Run::Does(automation)),
        reads("value", "what a parameter is at a beat, with its automation and modulators", &[LANE_TRACK, TARGET, TARGET_RETURN, TARGET_DEVICE, PARAM, AT], Run::Does(value)),
        reads("history", "the undo history: the steps there are, and the one the project is at", &[ENTRY], Run::Does(history)),
        reads("bank", "the clip bank: every clip there was, to place again", &[], Run::Does(bank)),
        reads("launcher", "the Clip Launcher's columns and slots, and what plays in it", &[], Run::Does(launcher)),
        reads("meters", "what the Meters panel reads, while it is shown: levels in dBFS, loudness in LUFS", &[], Run::Says("meters", Gives::Text("readings"))),
        reads("scope", "how the Scope panel is set, and how far each sound's trace in it swings", &[], Run::Says("scope", Gives::Text("readings"))),
    ],
};

const INPUT_OF: Param = Param { needed: false, about: "Only what the track with this id can have for its input", ..super::TRACK };
const IN_FOLDER: Param = Param::new("path", Kind::Text, "A folder's whole path; without it, the browser's folders");

pub static LIBRARY: Tool<Run> = Tool {
    name: "get_library",
    title: "What there is to use",
    about: "Tells what there is on this computer to make music with, and how mms is set up.",
    open: false,
    actions: &[
        reads("devices", "mms's own devices by kind", &[], Run::Does(devices)),
        reads("plugins", "the plugins found here", &[FIND], Run::Does(plugins)),
        reads("missing_plugins", "the plugins the project has that aren't here, and what plays in their place", &[], Run::Does(missing_plugins)),
        reads("files", "the folders and media files in a folder", &[IN_FOLDER], Run::Does(files)),
        reads("projects", "the projects that are open, a tab each", &[], Run::Does(projects)),
        reads("audio_inputs", "the device mms records from and what a track's input can be", &[], Run::Does(audio_inputs)),
        reads("audio_sources", "what in the project sound can be taken from, for a track's input or a device that listens to another: the tracks, and within each what comes out after its fader, its devices, their outputs and the devices in the chains on those", &[INPUT_OF], Run::Does(audio_sources)),
        reads("midi_inputs", "the MIDI devices, and whether mms listens to them", &[], Run::Does(midi_inputs)),
        reads("settings", "mms's settings, and those of the project", &[], Run::Does(settings)),
        reads("themes", "the colour themes", &[], Run::Does(themes)),
        reads("shortcuts", "every action with a keyboard shortcut", &[], Run::Does(shortcuts)),
        reads("layouts", "the layouts of the window and the panels in each", &[], Run::Does(layouts)),
    ],
};

const REGION: Param = Param::new("region", Kind::Numbers(&["x", "y", "width", "height"]), "Only this part of the window, in points from its top left corner");
const ALL_PIXELS: Param = Param::new("all_pixels", Kind::Flag, "Every pixel the screen has, for small things. Without it a point of the window is a pixel of the picture, so that what is at x, y there is at x, y for the input tool");
const SAVE_TO: Param = Param::new("path", Kind::Text, "Writes the PNG there too, for others to see: a file's whole path");

pub static SCREENSHOT: Tool<Run> = Tool {
    name: "screenshot",
    title: "Screenshot",
    about: "Gives a picture of mms's window as it is now.",
    open: false,
    actions: &[reads("", "", &[REGION, ALL_PIXELS, SAVE_TO], Run::Does(screenshot))],
};

fn param(p: &crate::model::Param) -> Value {
    json!({ "value": round(p.value), "is": p.format(p.value) })
}

impl App {
    fn device_told(&self, d: &Device) -> Value {
        let plugins = &self.audio.plugins;
        json!({
            "id": d.id.0,
            "name": d.name,
            "kind": d.kind.key(),
            "plugin": d.plugin.as_ref().map(|p| p.format.key()),
            "params": d.params.len(),
            "off": !d.enabled,
            "stands_in_for": d.stands_in_for.map(|o| o.0),
            "not_needed_here": d.stands_in_for.is_some() && !d.on(),
            "on_output": d.branch.map(|b| json!({ "device": b.source.0, "output": b.output + 1 })),
            "key_input": d.sidechain.map(|s| s.key()),
            "preset": d.preset,
            "editor_open": plugins.editor_open(d.id) || self.session.synth_editors.contains(&d.id),
            "error": plugins.errors.get(&d.id),
            "latency_samples": Some(plugins.latency(d.id)).filter(|n| *n > 0),
            "process": match plugins.process(d.id) {
                crate::plugin::Process::Shared => None,
                crate::plugin::Process::Own(_) => Some("own"),
                crate::plugin::Process::Track(_) => Some("track"),
            },
        })
    }

    fn track_told(&self, t: &Track) -> Value {
        json!({
            "id": t.id.0,
            "name": t.name,
            "group": t.group,
            "return": t.is_return,
            "in_group": t.parent.map(|p| p.0),
            "collapsed": t.collapsed,
            "volume": t.volume.format(t.volume.value),
            "pan": t.pan.format(t.pan.value),
            "sends": t.sends.iter().filter(|s| !s.untouched()).map(|s| json!({ "return": s.to.0, "amount": s.amount.format(s.amount.value), "pre": s.pre })).collect::<Vec<_>>(),
            "mute": t.mute,
            "solo": t.solo,
            "inverted": t.invert,
            "armed": t.arm,
            "input": Some(t.input.key()).filter(|i| i != "none"),
            "monitor": Some(t.monitor).filter(|m| *m != Default::default()).map(|m| m.key()),
            "own_process": t.own_process,
            "automation_lanes": Some(t.automation.len()).filter(|n| *n > 0),
            "clips": t.clips.len(),
            "level": round(self.session.meters.get(&t.id).map_or(0.0, |m| m[0].max(m[1]))),
            "devices": t.devices.iter().map(|d| self.device_told(d)).collect::<Vec<_>>(),
        })
    }
}

fn state(app: &mut App, _: &egui::Context, _: &Args) -> Told {
    let (s, p) = (&app.session, &app.project);
    let t = &s.transport;
    let selection = &s.selection;
    let ids = |ids: &std::collections::BTreeSet<crate::model::Uid>| ids.iter().map(|i| i.0).collect::<Vec<_>>();
    let audio = match &app.audio.status {
        Some(status) => json!({ "host": status.host, "sample_rate": status.sample_rate, "load_percent": (app.audio.load() * 100.0).round(), "dropouts": app.audio.xruns() }),
        None => json!({ "stopped": true, "error": app.audio.error }),
    };
    let render = match (&app.render, &s.render_status) {
        (Some(job), Some((done, stage))) => json!({ "path": job.path, "percent": (done * 100.0).round(), "stage": stage }),
        (None, Some((_, stage))) => json!({ "stage": stage }),
        _ => Value::Null,
    };
    let mut out = told(json!({
        "project": { "name": app.display_name(), "path": app.path, "unsaved_changes": app.dirty(), "shared": app.multiplayer.is_some(), "tabs": app.project_tabs().len() },
        "transport": { "counting_in": t.counting, "loop": t.looping, "play_from": t.cue.map(round) },
        "selected": {
            "track": selection.track.map(|t| t.0),
            "clips": ids(&selection.clips),
            "devices": ids(&selection.devices),
            "notes": selection.notes.iter().collect::<Vec<_>>(),
            "time": selection.time.map(|t| json!({ "start": round(t.start), "end": round(t.end), "tracks": ids(&selection.time_tracks), "lanes": selection.time_lanes.iter().map(|(t, l)| json!({ "track": t.0, "lane": l })).collect::<Vec<_>>() })),
            "tool": s.tool.key(),
            "grid": s.grid.label(),
        },
        "view": {
            "layout": s.layouts.current().name,
            "tabs": s.tabbed_panels.iter().filter_map(|t| Some((t.name.clone(), s.open_tab(t)?.key().into()))).collect::<serde_json::Map<_, _>>(),
            "open_clip": selection.editor_clip.map(|c| c.0),
        },
        "tracks": p.tracks.iter().map(|t| app.track_told(t)).collect::<Vec<_>>(),
        "master": app.track_told(&p.master),
        "audio": audio,
        "render": render,
        "clip_exports_running": Some(app.exports.len()).filter(|n| *n > 0),
        "scanning_plugins": s.scanning_plugins,
        "mms_said": s.status.as_ref().map(|s| s.0.as_str()),
    }));
    // These say something also when they are off.
    let transport = &mut out["transport"];
    for (name, value) in [("playing", json!(t.playing)), ("recording", json!(t.recording)), ("playhead", json!(round(t.playhead))), ("tempo", json!(p.tempo)), ("loop_range", json!([p.loop_range.0, p.loop_range.1])), ("section", section(&p.meter_at(t.playhead)))] {
        transport[name] = value;
    }
    Ok(out.into())
}

/// What a clip holds, in short.
fn content(clip: &Clip) -> Value {
    let slices = Some(clip.content.slices().iter().count()).filter(|n| *n > 0);
    match &clip.content {
        ClipContent::Midi(m) => json!({ "notes": m.notes.len(), "layers": Some(m.layers.len()).filter(|n| *n > 0), "takes": Some(m.takes.len()).filter(|n| *n > 0), "slices": slices }),
        ClipContent::Audio(m) | ClipContent::Video(m) => json!({ "file": m.path, "takes": Some(m.takes.len()).filter(|n| *n > 0), "slices": slices }),
        ClipContent::Animation(d) => json!({ "frames": d.frames.len(), "slices": slices }),
    }
}

/// A kind of clip as the tools call it.
fn clip_kind(clip: &Clip) -> String {
    clip.kind().label().to_lowercase()
}

fn clips(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let only: Option<u64> = args.get("track");
    if let Some(id) = only.filter(|id| !app.project.tracks.iter().any(|t| t.id.0 == *id)) {
        return Err(format!("no track {id} (get_state lists them)"));
    }
    let clips = app.project.tracks.iter().filter(|t| only.is_none_or(|id| t.id.0 == id)).flat_map(|t| t.clips.iter().map(move |c| (t, c)));
    let clips = clips.map(|(t, c)| {
        json!({
            "id": c.id.0,
            "track": t.id.0,
            "kind": clip_kind(c),
            "name": c.name,
            "start": round(c.start),
            "length": round(c.length),
            "content_offset": Some(round(c.offset)).filter(|o| *o != 0.0),
            "loop": c.loop_region.map(|(a, b)| [round(a), round(b)]),
            "linked_as": c.link.map(|l| l.0),
            "muted": c.muted,
            "fades": Some([round(c.fade_in), round(c.fade_out)]).filter(|f| *f != [0.0, 0.0]),
            "holds": content(c),
        })
    });
    // An empty list is an answer.
    Ok(json!({ "clips": clips.map(told).collect::<Vec<_>>() }).into())
}

fn midi(clip: &Clip) -> Result<&crate::model::MidiData, String> {
    match &clip.content {
        ClipContent::Midi(m) => Ok(m),
        _ => Err(format!("clip {} is no MIDI clip but {}", clip.id.0, clip_kind(clip))),
    }
}

fn note(n: &Note) -> Value {
    let mut out = json!({ "pitch": n.pitch, "name": note_name(n.pitch), "start": round(n.start), "length": round(n.length), "velocity": round(n.velocity), "pan": Some(round(n.pan)).filter(|p| *p != 0.0) });
    for kind in ExpressionKind::ALL.into_iter().filter(|k| !n.curve(*k).is_empty()) {
        let curve = n.curve(kind);
        out["expression"][kind.key()] = curve.iter().zip(kind.pairs(curve)).map(|(p, (at, value))| json!({ "at": round(at), "value": round(value), "shape": shape(p) })).collect();
    }
    out
}

fn shape(p: &AutomationPoint) -> Option<&'static str> {
    Some(p.shape).filter(|s| *s != AutomationShape::Curve).map(|s| s.key())
}

fn notes(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let picked = &app.session.selection.notes;
    let told_of = |n: &Note| {
        let mut out = note(n);
        out["id"] = n.id.into();
        out["selected"] = picked.contains(&n.id).into();
        told(out)
    };
    let notes: Vec<Value> = midi(app.clip_at(args)?)?.notes.iter().map(told_of).collect();
    Ok(json!({ "notes": notes }).into())
}

fn played(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let clip = app.clip_at(args)?;
    midi(clip)?;
    Ok(json!({ "notes": clip.laid_notes(&|_| true).iter().map(|n| told(note(n))).collect::<Vec<_>>() }).into())
}

fn layers(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    use crate::model::note_ops::LayerKind;
    let layers = midi(app.clip_at(args)?)?.layers.iter().map(|l| {
        let s = &l.settings;
        let settings = match l.kind {
            LayerKind::Quantize => json!({ "strength": s.strength, "ends": s.ends, "pattern": s.pattern.key(), "accent": s.accent }),
            LayerKind::Arpeggiate => json!({ "direction": s.direction.key(), "octaves": s.octaves, "gate": s.gate }),
            LayerKind::Legato => json!({ "gap": s.gap }),
            LayerKind::Slide => json!({ "glide": s.glide }),
            LayerKind::Strum => json!({ "spread": s.spread, "direction": s.direction.key(), "ramp": s.ramp }),
            LayerKind::Humanize => json!({ "velocity": s.velocity, "pan": s.pan, "pressure": s.pressure, "timbre": s.timbre, "seed": s.seed }),
        };
        json!({ "kind": l.kind.key(), "start": round(l.start), "end": round(l.end), "grid": l.grid, "on": l.enabled, "settings": settings })
    });
    Ok(json!({ "layers": layers.collect::<Vec<_>>() }).into())
}

fn slices(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let slices = app.clip_at(args)?.content.slices();
    let list = slices.iter().map(|s| {
        json!({
            "id": s.id,
            "start": round(s.start),
            "length": round(s.length),
            "source": round(s.source),
            "reversed": s.reversed,
            "fades": Some([round(s.fade_in), round(s.fade_out)]).filter(|f| *f != [0.0, 0.0]),
            "crossfade_in": Some(round(slices.crossfade_in(s.id))).filter(|c| *c > 0.0),
        })
    });
    let list: Vec<Value> = list.map(told).collect();
    let extent = (!list.is_empty()).then(|| [round(slices.extent.0), round(slices.extent.1)]);
    Ok(json!({ "slices": list, "original": extent }).into())
}

fn takes(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let clip = app.clip_at(args)?;
    let (takes, comp): (Vec<Value>, _) = match &clip.content {
        ClipContent::Midi(m) => {
            let drawn = std::iter::once((0, &m.notes));
            let takes = drawn.chain(m.takes.iter().map(|t| (t.id, &t.notes)));
            (takes.map(|(id, notes)| json!({ "id": id, "notes": notes.iter().map(|n| told(note(n))).collect::<Vec<_>>() })).collect(), &m.comp)
        }
        ClipContent::Audio(m) => {
            let own = std::iter::once(json!({ "id": 0, "file": m.path }));
            (own.chain(m.takes.iter().map(|t| json!({ "id": t.id, "file": t.path, "shift_seconds": round(t.shift) }))).collect(), &m.comp)
        }
        _ => return Err("not a MIDI or audio clip".into()),
    };
    let plays: Vec<Value> = comp.iter().map(|c| json!({ "start": round(c.start), "end": round(c.end), "take": c.take })).collect();
    Ok(json!({ "takes": takes, "plays": plays }).into())
}

fn markers(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let list = |markers: &[WarpMarker]| markers.iter().map(|m| json!({ "id": m.id, "beat": round(m.beat), "source": round(m.source) })).collect::<Vec<_>>();
    Ok(match &app.clip_at(args)?.content {
        ClipContent::Audio(m) | ClipContent::Video(m) => {
            json!({ "mode": m.stretch.key(), "picture": m.picture.key(), "stretched": m.stretched(), "file_tempo": m.tempo.map(round), "markers": list(&m.markers) }).into()
        }
        ClipContent::Animation(d) => json!({ "stretched": d.warped(), "markers": list(&d.markers) }).into(),
        ClipContent::Midi(_) => return Err("a MIDI clip isn't stretched".into()),
    })
}

/// The file of an audio or video clip.
fn media(app: &App, args: &Args) -> Result<std::path::PathBuf, String> {
    match &app.clip_at(args)?.content {
        ClipContent::Audio(m) | ClipContent::Video(m) => m.path.clone().ok_or_else(|| "the clip has no file".into()),
        _ => Err("not an audio or video clip".into()),
    }
}

fn transients(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let path = media(app, args)?;
    let found = app.video.transients(&path).ok_or("still analysing the file: ask again in a moment")?;
    Ok(json!({ "seconds": found.iter().map(|t| round(*t)).collect::<Vec<_>>() }).into())
}

fn beat_grid(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let path = media(app, args)?;
    let grid = app.video.beat_grid(&path).ok_or("still analysing the file: ask again in a moment")?.ok_or("no steady tempo found")?;
    Ok(json!({ "bpm": round(grid.bpm), "steady": grid.steady, "first_downbeat": grid.downbeat(app.project.beats_per_bar as usize), "beats": grid.beats.iter().map(|b| round(*b)).collect::<Vec<_>>() }).into())
}

fn frames(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let ClipContent::Animation(d) = &app.clip_at(args)?.content else { return Err("not an animation clip".into()) };
    Ok(json!({ "frames": d.frames.iter().map(|f| json!({ "beat": round(f.beat), "strokes": f.strokes.len() })).collect::<Vec<_>>() }).into())
}

fn params(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let find = args.get::<String>("find").unwrap_or_default().to_lowercase();
    let (track, d) = app.device_at(args)?;
    let params = d.params.iter().enumerate().filter(|(_, p)| p.name.to_lowercase().contains(&find)).map(|(i, p)| {
        let mut out = param(p);
        out["index"] = i.into();
        out["name"] = p.name.as_str().into();
        out["choices"] = p.labels.to_vec().into();
        told(out)
    });
    Ok(json!({ "name": d.name, "track": track.id.0, "params": params.collect::<Vec<_>>() }).into())
}

fn points(points: &[AutomationPoint]) -> Vec<Value> {
    let handles = |p: &AutomationPoint| (p.shape == AutomationShape::Bezier).then(|| p.handles.iter().flatten().map(|v| round(*v)).collect::<Vec<_>>());
    let point = |p: &AutomationPoint| json!({ "beat": round(p.beat), "value": round(p.value), "shape": shape(p), "tension": Some(round(p.tension)).filter(|t| *t != 0.0), "handles": handles(p) });
    points.iter().map(|p| told(point(p))).collect()
}

fn modulators(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let (track, d) = app.device_at(args)?;
    let list = d.modulators.iter().enumerate().map(|(i, m)| {
        let moves = m.targets.iter().map(|t| json!({ "what": track.param_label(t.target), "amount": round(t.amount) }));
        let follows = (m.source == ModSource::Audio).then(|| {
            let set = m.follow.params.iter().map(|p| (p.name.clone(), json!(p.format(p.value)))).collect::<serde_json::Map<_, _>>();
            json!({ "sound": d.followed(m).map_or("its own track".to_string(), |s| s.key()), "set": set, "is_at": round(m.follow.now.get()) })
        });
        json!({ "index": i, "source": m.source.key(), "follows": follows, "length": m.length, "length_is": crate::model::mod_length_label(m.length, app.project.beats_per_bar), "points": points(&m.points), "moves": moves.collect::<Vec<_>>() })
    });
    Ok(json!({ "modulators": list.collect::<Vec<_>>() }).into())
}

fn presets(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let (_, d) = app.device_at(args)?;
    if !crate::presets::supported(d) {
        return Err(if d.plugin.is_some() { "a plugin keeps its own presets" } else { "it has nothing to set" }.into());
    }
    let list: Vec<Value> = crate::presets::list(&d.name, d.kind).iter().map(|p| told(json!({ "name": p.name, "file": p.path }))).collect();
    Ok(told(json!({ "on": d.preset, "changed_since": d.preset.is_some() && crate::presets::edited(d), "presets": list })).into())
}

fn outputs(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let (track, d) = app.device_at(args)?;
    let index = track.devices.iter().position(|x| x.id == d.id).unwrap_or_default();
    let list = track.listed_outputs(index).into_iter().map(|(output, name, on)| {
        let branch = crate::model::Branch { source: d.id, output };
        let chain: Vec<Value> = track.chain(Some(branch)).iter().map(|i| json!({ "id": track.devices[*i].id.0, "name": track.devices[*i].name })).collect();
        told(json!({ "output": output + 1, "name": name, "off": !on, "shown": app.session.open_outputs.contains(&branch), "devices": chain }))
    });
    Ok(json!({ "outputs": list.collect::<Vec<_>>() }).into())
}

fn pattern(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let (_, d) = app.device_at(args)?;
    let pattern = d.pattern.ok_or("this device plays no pattern")?;
    let steps = pattern.playing().iter().map(|s| match d.name.as_str() {
        "Arpeggiator" => json!({ "play": s.play.key(), "velocity": s.velocity, "ratchet": s.ratchet, "semitones": s.semitones() }),
        _ => told(json!({ "note": note_name(s.note), "play": s.play.key(), "accent": s.accent, "slide": s.slide })),
    });
    Ok(json!({ "length": pattern.length, "steps": steps.collect::<Vec<_>>() }).into())
}

fn kit(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let kit = app.device_at(args)?.1.kit.as_ref().ok_or("this device has no kit")?;
    let pads = kit.pads.iter().enumerate().map(|(i, p)| told(json!({ "pad": i + 1, "name": p.name, "note": note_name(p.note), "source": p.source.key(), "choke": Some(p.choke).filter(|c| *c > 0), "preset": p.preset })));
    let patterns = kit.patterns.iter().enumerate().map(|(i, p)| {
        let lines = (0..kit.pads.len()).map(|pad| (pad, p.line(pad))).filter(|(_, line)| line.chars().any(|c| c != '.'));
        json!({ "pattern": i + 1, "note": note_name(p.note), "length": p.length, "steps": lines.map(|(pad, line)| json!({ "pad": pad + 1, "steps": line })).collect::<Vec<_>>() })
    });
    Ok(json!({ "pads": pads.collect::<Vec<_>>(), "patterns": patterns.collect::<Vec<_>>() }).into())
}

fn cycle(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let cycle = app.device_at(args)?.1.cycle.as_ref().ok_or("the device has no cycle (only Time does)")?;
    Ok(json!({ "length": cycle.length, "length_is": crate::model::mod_length_label(cycle.length, app.project.beats_per_bar), "points": points(&cycle.points) }).into())
}

fn inputs(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let (_, d) = app.device_at(args)?;
    let inputs = d.inputs.iter().map(|i| told(json!({ "name": i.clip, "label": i.label, "main": i.main, "mask": i.mask, "optional": i.optional, "from_track": i.source.map(|s| s.0) })));
    let others = d.extras.iter().map(|x| json!({ "name": x.name, "label": x.label }));
    Ok(json!({ "inputs": inputs.collect::<Vec<_>>(), "others": others.collect::<Vec<_>>() }).into())
}

fn section(m: &crate::model::Section) -> Value {
    json!({
        "start": m.start,
        "beats_per_bar": m.beats_per_bar,
        "swing_percent": (m.swing * 100.0).round(),
        "swing_of": crate::model::division::label(m.swing_unit, &crate::ui::sections::swing_units()),
        "scale": m.scale.map(|s| format!("{} {}", crate::model::NOTE_NAMES[s.root as usize], s.kind.key())),
    })
}

fn sections(app: &mut App, _: &egui::Context, _: &Args) -> Told {
    Ok(json!({ "sections": app.project.meters().iter().map(section).collect::<Vec<_>>() }).into())
}

/// The track with that id, the master too.
fn any_track<'a>(app: &'a App, args: &Args) -> Result<&'a Track, String> {
    let id = args.need("track")?;
    app.project.track(crate::model::Uid(id)).ok_or_else(|| format!("no track {id} (get_state lists them)"))
}

fn automation(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let track = any_track(app, args)?;
    let lanes = track.automation.iter().enumerate().map(|(i, l)| json!({ "lane": i, "of": track.param_label(l.target), "points": points(&l.points) }));
    Ok(json!({ "lanes": lanes.collect::<Vec<_>>() }).into())
}

fn value(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let track = any_track(app, args)?;
    let target = match args.need::<String>("target")?.as_str() {
        "volume" => crate::model::ParamTarget::Volume,
        "pan" => crate::model::ParamTarget::Pan,
        "send" => crate::model::ParamTarget::Send(crate::model::Uid(args.need("target_return")?)),
        _ => crate::model::ParamTarget::Device { device: crate::model::Uid(args.need("target_device")?), param: args.need("param")? },
    };
    let beat = args.get("beat").unwrap_or(app.session.transport.playhead);
    let of = track.param(target).ok_or("the track has no such parameter")?;
    let value = track.live_value(target, beat).unwrap_or(of.value);
    Ok(json!({ "beat": round(beat), "value": round(value), "is": of.format(value) }).into())
}

fn history(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let (mine, theirs) = (app.history.entries(), app.history.theirs());
    if let Some(n) = args.get::<usize>("entry") {
        let entry = mine.get(n - 1).ok_or_else(|| format!("no step {n}: there are {}", mine.len()))?;
        return Ok(json!({ "step": n, "label": entry.label, "did": entry.ops.iter().map(|op| op.to_string()).collect::<Vec<_>>() }).into());
    }
    let steps = app.history.rows().into_iter().filter_map(|row| match row {
        crate::history::Row::Mine(0) => None,
        crate::history::Row::Mine(p) => Some(json!({ "step": p, "label": mine[p - 1].label, "follows": mine[p - 1].parent })),
        crate::history::Row::Theirs(k) => Some(json!({ "label": theirs[k].label, "by": theirs[k].by })),
    });
    Ok(json!({ "at": app.history.cursor(), "steps": steps.collect::<Vec<_>>() }).into())
}

fn bank(app: &mut App, _: &egui::Context, _: &Args) -> Told {
    let entries = app.project.bank.iter().map(|e| {
        let track = app.project.track(e.track);
        told(json!({ "id": e.id().0, "kind": clip_kind(&e.clip), "name": e.clip.name, "length": round(e.clip.length), "track": track.map(|t| t.id.0), "deleted_track": e.track_name.as_ref().filter(|_| track.is_none()), "holds": content(&e.clip) }))
    });
    Ok(json!({ "clips": entries.collect::<Vec<_>>() }).into())
}

fn launcher(app: &mut App, _: &egui::Context, _: &Args) -> Told {
    let (launch, project) = (&app.session.launch, &app.project);
    let playhead = app.session.transport.playhead;
    let columns = crate::ui::launcher::columns(project, &app.session.launcher_folded).into_iter().map(|i| {
        let t = &project.tracks[i];
        told(json!({ "track": t.id.0, "name": t.name, "group": t.group, "folded": app.session.launcher_folded.contains(&t.id) }))
    });
    let slots = project.slots.iter().map(|slot| {
        let state = match launch.state(slot.track, slot.row, playhead).0 {
            crate::launch::State::Idle => None,
            crate::launch::State::Queued => Some("queued"),
            crate::launch::State::Playing => Some("playing"),
            crate::launch::State::Recording => Some("recording"),
            crate::launch::State::Stopping => Some("stopping"),
        };
        told(json!({ "track": slot.track.0, "row": slot.row, "clip": slot.clip.id.0, "kind": clip_kind(&slot.clip), "name": slot.clip.name, "length": round(slot.clip.length), "is": state }))
    });
    let queued = launch.queued.iter().map(|q| told(json!({ "track": q.track.0, "row": q.row, "stop": q.row.is_none(), "beat": round(q.at) })));
    Ok(json!({
        "quantize": launch.quantize.key(),
        "keys": launch.keys,
        "rows": project.launcher_rows(),
        "columns": columns.collect::<Vec<_>>(),
        "slots": slots.collect::<Vec<_>>(),
        "queued": queued.collect::<Vec<_>>(),
    })
    .into())
}

fn devices(_: &mut App, _: &egui::Context, _: &Args) -> Told {
    let kinds = DeviceKind::ALL.into_iter().map(|kind| (kind.key().to_string(), json!(Device::catalog(kind))));
    Ok(Value::Object(kinds.collect()).into())
}

fn plugins(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let find = args.get::<String>("find").unwrap_or_default().to_lowercase();
    let found = app.session.plugin_list.iter().filter(|p| p.name.to_lowercase().contains(&find) || p.vendor.to_lowercase().contains(&find));
    let list = found.map(|p| {
        // An Audio Unit is in no file mms knows of.
        json!({ "name": p.name, "vendor": p.vendor, "format": p.format.key(), "kind": p.kind().key(), "file": (p.format != PluginFormat::Au).then_some(&p.path) })
    });
    Ok(json!({ "plugins": list.map(told).collect::<Vec<_>>(), "scanning": app.session.scanning_plugins }).into())
}

fn missing_plugins(app: &mut App, _: &egui::Context, _: &Args) -> Told {
    let list = app.session.multiplayer.missing.iter().map(|m| told(json!({ "name": m.name, "devices": m.devices.iter().map(|d| d.0).collect::<Vec<_>>(), "tracks": m.tracks, "played_by": m.stand_in })));
    Ok(json!({ "plugins": list.collect::<Vec<_>>() }).into())
}

fn files(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let Some(dir) = args.get::<String>("path") else {
        return Ok(json!({ "folders": crate::config::settings().browser_folders }).into());
    };
    let dir = Path::new(&dir);
    if !dir.is_dir() {
        return Err(format!("no folder {}", dir.display()));
    }
    app.browser.refresh(Some(dir));
    let (folders, files): (Vec<_>, Vec<_>) = app.browser.list(dir).into_iter().partition(|(_, is_dir)| *is_dir);
    let paths = |list: Vec<(std::path::PathBuf, bool)>| list.into_iter().map(|(p, _)| p).collect::<Vec<_>>();
    Ok(json!({ "folders": paths(folders), "files": paths(files) }).into())
}

fn projects(app: &mut App, _: &egui::Context, _: &Args) -> Told {
    let tabs = app.project_tabs().into_iter().enumerate().map(|(i, t)| told(json!({ "tab": i + 1, "name": t.name, "path": t.path, "unsaved_changes": t.dirty, "in_front": i == app.front })));
    Ok(json!({ "projects": tabs.collect::<Vec<_>>() }).into())
}

fn audio_inputs(app: &mut App, _: &egui::Context, _: &Args) -> Told {
    let inputs = app.audio.inputs();
    let channels = if inputs.device.is_some() { inputs.channels } else { 0 };
    let choices: Vec<String> = crate::model::TrackInput::choices(channels, inputs.system.is_ok()).iter().map(|i| i.key()).collect();
    let hint = |silent: bool, system| silent.then(|| crate::audio::silence_hint(system));
    Ok(told(json!({
        "device": inputs.device,
        "channels": inputs.channels,
        "recording_from_it": inputs.open,
        "error": inputs.error,
        "hint": hint(inputs.silent, false),
        "system_sound": { "can_be_recorded": inputs.system.is_ok(), "why_not": inputs.system.as_ref().err(), "recording_it": inputs.system_open, "hint": hint(inputs.system_silent, true) },
        "track_inputs": choices,
    }))
    .into())
}

fn audio_sources(app: &mut App, _: &egui::Context, args: &Args) -> Told {
    let outlets = match args.get::<u64>(INPUT_OF.name) {
        Some(id) => app.project.input_sources(app.project.track_index(Uid(id)).ok_or_else(|| format!("no track {id} (get_state lists them)"))?),
        None => app.project.outlets(),
    };
    fn listed(outlets: &[Outlet]) -> Value {
        outlets.iter().map(|o| json!({ "name": o.name, "key": o.source.key(), "within": listed(&o.within) })).collect()
    }
    Ok(json!({ "sources": told(listed(&outlets)) }).into())
}

fn midi_inputs(app: &mut App, _: &egui::Context, _: &Args) -> Told {
    let ports = app.midi.ports.iter().map(|p| json!({ "name": p.name, "on": p.enabled, "connected": p.connected }));
    Ok(told(json!({ "ports": ports.collect::<Vec<_>>(), "error": app.midi.error, "mpe": app.midi.mpe(), "events_so_far": app.midi.activity() })).into())
}

fn settings(app: &mut App, _: &egui::Context, _: &Args) -> Told {
    use crate::ui::transport::BarItem;
    let (c, s) = (crate::config::settings(), &app.project.settings);
    Ok(json!({
        "mms": {
            "preview_autoplay": c.preview_autoplay,
            "preview_volume": round(c.preview_volume),
            "audio_export": c.audio_export.key(),
            "video_quality": c.video_quality,
            "auto_stretch": c.auto_stretch,
            "device_params": c.device_params.key(),
            "clip_opacity": (c.clip_opacity * 100.0).round(),
            "oversampling": c.oversampling.key(),
            "render_oversampling": c.render_oversampling.key(),
            "name": c.person(),
            "relay": c.relay,
            "audio_input": c.audio_input.as_deref().unwrap_or("auto"),
            "browser_folders": c.browser_folders,
            "plugin_folders": app.session.plugin_paths,
            "top_bar": BarItem::ALL.iter().filter(|i| i.shown(&c)).map(|i| i.key()).collect::<Vec<_>>(),
        },
        "project": {
            "metronome": s.metronome,
            "comping": s.comping,
            "count_in": s.count_in,
            "input_quantize": s.input_quantize,
            "render_format": s.render_format,
            "render_height": s.render_height,
            "render_fps": s.render_fps,
            "render_tail": s.render_tail,
            "render_loop": s.render_loop,
        },
    })
    .into())
}

fn themes(_: &mut App, _: &egui::Context, _: &Args) -> Told {
    let list = crate::ui::theme::themes().into_iter().map(|(name, theme)| told(json!({ "name": name, "dark": theme.as_ref().is_ok_and(|t| t.dark), "error": theme.err() })));
    Ok(json!({ "on": crate::ui::theme::name(), "themes": list.collect::<Vec<_>>() }).into())
}

fn shortcuts(_: &mut App, _: &egui::Context, _: &Args) -> Told {
    let list = crate::keymap::specs().iter().map(|s| json!({ "shortcut": s.id, "does": s.label, "keys": crate::keymap::text(s.action) }));
    Ok(json!({ "shortcuts": list.map(told).collect::<Vec<_>>() }).into())
}

fn layouts(app: &mut App, _: &egui::Context, _: &Args) -> Told {
    let layouts = &app.session.layouts;
    let list = layouts.list.iter().enumerate().map(|(i, l)| {
        let panels = |slots: &[crate::ui::layout::Slot]| slots.iter().map(|s| s.panel.key()).collect::<Vec<_>>();
        told(json!({
            "name": l.name,
            "on": i == layouts.current,
            "left": panels(&l.left),
            "right": panels(&l.right),
            "top": panels(&l.top),
            "bottom": panels(&l.bottom),
            "center": panels(&l.center),
            "windows": l.windows.iter().map(|w| w.panel.key()).collect::<Vec<_>>(),
        }))
    });
    let tabbed = app.session.tabbed_panels.iter().map(|t| json!({ "name": t.name, "views": t.tabs.iter().map(|v| v.key()).collect::<Vec<_>>() }));
    Ok(json!({ "layouts": list.collect::<Vec<_>>(), "tabbed_panels": tabbed.collect::<Vec<_>>() }).into())
}

fn screenshot(_: &mut App, ctx: &egui::Context, args: &Args) -> Told {
    let points = ctx.pixels_per_point();
    let region: Option<[f32; 4]> = args.get("region");
    let shrink = if args.on("all_pixels") { 1.0 } else { points };
    let path: Option<std::path::PathBuf> = args.get("path");
    Ok(Reply::Look(Box::new(move |window| {
        let [width, height] = window.size.map(|n| n as f32);
        let [x, y, w, h] = region.unwrap_or([0.0, 0.0, width / points, height / points]);
        let part = egui::Rect::from_min_size(egui::pos2(x, y) * points, egui::vec2(w, h) * points).intersect(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height)));
        if part.width() < 1.0 || part.height() < 1.0 {
            return Err(format!("that is outside the window, which is {:.0} by {:.0}", width / points, height / points));
        }
        let picture = shrunk(window, part, shrink);
        if let Some(path) = &path {
            crate::control::write_png(path, &picture)?;
        }
        let at = [part.left() / points, part.top() / points, part.width() / points, part.height() / points].map(round);
        let value = told(json!({ "shows": at, "pixels_per_point": round(points / shrink), "path": path }));
        Ok(Answer { value, picture: Some(crate::control::png(&picture)?) })
    })))
}

/// `part` of a picture, `by` times smaller: each pixel the mean of those it stands for.
fn shrunk(image: &ColorImage, part: egui::Rect, by: f32) -> ColorImage {
    let [left, top] = [part.left(), part.top()].map(|v| v as usize);
    let [width, height] = [part.width(), part.height()].map(|v| ((v / by) as usize).max(1));
    // The pixels of a line that the `i`th of the new ones covers.
    let covers = |i: usize, start: usize, all: usize| {
        let from = start + (i as f32 * by) as usize;
        let to = start + ((i + 1) as f32 * by).ceil() as usize;
        from.min(all - 1)..to.clamp(from.min(all - 1) + 1, all)
    };
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let (mut sum, mut count) = ([0u32; 4], 0);
            for row in covers(y, top, image.size[1]) {
                for column in covers(x, left, image.size[0]) {
                    let pixel = image.pixels[row * image.size[0] + column].to_array();
                    (0..4).for_each(|c| sum[c] += u32::from(pixel[c]));
                    count += 1;
                }
            }
            let [r, g, b, a] = sum.map(|c| (c / count) as u8);
            pixels.push(Color32::from_rgba_premultiplied(r, g, b, a));
        }
    }
    ColorImage::new([width, height], pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_shrinks_to_the_part_asked_for() {
        // Columns of 0, 10, 20 and so on.
        let image = ColorImage::new([8, 4], (0..32).map(|i| Color32::from_gray((i % 8) as u8 * 10)).collect());
        let half = shrunk(&image, egui::Rect::from_min_size(egui::pos2(2.0, 0.0), egui::vec2(4.0, 4.0)), 2.0);
        assert_eq!(half.size, [2, 2]);
        assert_eq!(half.pixels[0], Color32::from_gray(25));
        assert_eq!(half.pixels[3], Color32::from_gray(45));
        let same = shrunk(&image, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(8.0, 4.0)), 1.0);
        assert_eq!(same.pixels, image.pixels);
    }
}
