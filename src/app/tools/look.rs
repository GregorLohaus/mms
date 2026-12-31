//! What agents are told: the state of the app, the clips, devices and song, what there is to use, and
//! a picture of the window. Nothing here changes anything.

use std::path::Path;

use eframe::egui::{self, Color32, ColorImage};
use serde_json::{Value, json};

use super::{ANALYSING, App, BEAT, CLIP, Did, ANY_TRACK, PARAM, Reply, Run, TARGET, TARGET_DEVICE, TARGET_RETURN, reads, round, told};
use crate::mcp::tool::{Answer, Args, Kind, Param, Tool};
use crate::model::pattern::note_name;
use crate::nebula::{Cloud, Kind as Sort, Known, Nature};
use crate::model::{AutomationPoint, AutomationShape, Clip, ClipContent, Device, DeviceKind, ExpressionKind, ModSource, Note, Outlet, PluginFormat, Track, Uid, WarpMarker};
use crate::model::sampler::Zone;
use crate::script::Language;

pub static STATE: Tool<Run> = Tool {
    name: "get_state",
    title: "State of the project",
    about: "Tells how mms is now: the project and its tracks with their devices, the transport, what is selected and open, the audio engine, exports that run and what mms last said.",
    open: false,
    actions: &[reads("", "", &[], state)],
};

const IN_TRACK: Param = Param { needed: false, about: "Only the clips of the track with this id", ..super::TRACK };

pub static CLIPS: Tool<Run> = Tool {
    name: "get_clips",
    title: "Clips",
    about: "Tells of the clips in the arrangement: all of them, or all there is in one.",
    open: false,
    actions: &[
        reads("list", "every clip, with where it is and what it holds", &[IN_TRACK], clips),
        reads("notes", "a MIDI clip's notes as they are drawn", &[CLIP], notes),
        reads("played", "what a MIDI clip plays, in song beats: its notes as its takes, slices, layers and loop have them", &[CLIP], played),
        reads("layers", "a MIDI clip's layers of note effects", &[CLIP], layers),
        reads("slices", "the slices a clip is made of", &[CLIP], slices),
        reads("takes", "the takes recorded in a clip, and which plays when", &[CLIP], takes),
        reads("markers", "how a clip is stretched, and its stretch markers", &[CLIP], markers),
        reads("transients", "where the hits in its file are, in seconds", &[CLIP, super::SUNG], transients),
        reads("sung", "the notes sung in its file, one voice at a time: each one's start and end in seconds of the file, where it is heard, the pitch it was sung at and is moved to, and what else clip_pitch made of it", &[CLIP, super::arrange::FILE_TAKE], sung),
        reads("beat_grid", "the tempo and beats found in its file, in seconds", &[CLIP], beat_grid),
        reads("flow", "how far a video clip's frames made for slow motion are", &[CLIP], flow),
        reads("frames", "the drawn frames of an animation clip", &[CLIP], frames),
    ],
};

pub static DEVICE: Tool<Run> = Tool {
    name: "get_device",
    title: "A device",
    about: "Tells of one device of a track, by its id.",
    open: false,
    actions: &[
        reads("params", "its parameters: each one's index, value from 0 to 1, and what that means", &[super::DEVICE, FIND], params),
        reads("modulators", "its modulators, their curves and what they move", &[super::DEVICE], modulators),
        reads("presets", "the presets there are for it, and the one it is on", &[super::DEVICE, FIND], presets),
        reads("outputs", "what a device with several outputs has on each", &[super::DEVICE], outputs),
        reads("pattern", "the steps of an Acid Synth or an Arpeggiator", &[super::DEVICE], pattern),
        reads("script", "what is written in a Script, what is wrong in it, and its knobs", &[super::DEVICE], script),
        reads("notes", "the notes a note effect plays over a stretch of the song: each one's start, pitch, length and velocity", &[super::DEVICE, super::sound::FROM_BEAT, super::sound::TO_BEAT], plays),
        reads("kit", "the Drum Machine's pads and patterns", &[super::DEVICE], kit),
        reads("zones", "the Sampler's zones and the slices of its loop", &[super::DEVICE], zones),
        reads("cycle", "a Time's cycle, a Shaper's shapes or a Ducker's curve", &[super::DEVICE], cycle),
        reads("mask", "the points of a Mask's path at the playhead, as move_mask_point takes them", &[super::DEVICE], mask),
        reads("inputs", "the pictures an effect takes, and the settings of an OFX one that aren't numbers", &[super::DEVICE], inputs),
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
        reads("sections", "the song's sections: each one's time signature, swing and scale", &[], sections),
        reads("automation", "a track's automation lanes with their points", &[ANY_TRACK], automation),
        reads("value", "what a parameter is at a beat, with its automation and modulators", &[ANY_TRACK, TARGET, TARGET_RETURN, TARGET_DEVICE, PARAM, AT], value),
        reads("history", "the undo history: the steps there are, and the one the project is at", &[ENTRY], history),
        reads("bank", "the clip bank: every clip there was, to place again", &[], bank),
        reads("launcher", "the Clip Launcher's columns and slots, and what plays in it", &[], launcher),
        reads("meters", "what the Meters panel reads, while it is shown: levels in dBFS, loudness in LUFS", &[], meters),
        reads("scope", "how the Scope panel is set, and how far each sound's trace in it swings", &[], scope),
    ],
};

const KEY_OF: Param = Param { needed: false, about: "Only what can key this device", ..super::DEVICE };
const INPUT_OF: Param = Param { needed: false, about: "Only what the track with this id can have for its input", ..super::TRACK };
const IN_FOLDER: Param = Param { needed: false, about: "A folder's whole path; without it, the browser's folders", ..super::PATH };

const SOUND_KIND: Param = Param::new("kind", Kind::Choice(|| Sort::ALL.into_iter().map(|k| k.key()).collect()), "Only this kind: snare has claps too, hat all bright noise, note chords and voices, texture noise and effects, loop beats, lines and songs");
/// How many files are told of unless more are asked for.
const FEW: usize = 20;
const MOST: Param = Param::new("count", Kind::count(1, 500), "How many at most; without it 20");
const SIMILAR_TO: Param = Param { about: "The whole path of a file in the browser's folders", ..super::PATH };

pub static LIBRARY: Tool<Run> = Tool {
    name: "get_library",
    title: "What there is to use",
    about: "Tells what there is on this computer to make music with, and how mms is set up.",
    open: false,
    actions: &[
        reads("devices", "mms's own devices by kind", &[], devices),
        reads("plugins", "the plugins found here", &[FIND], plugins),
        reads("missing_plugins", "the plugins the project has that aren't here, and what plays in their place", &[], missing_plugins),
        reads("files", "the folders and media files in a folder", &[IN_FOLDER], files),
        reads("sounds", "the samples and videos in the browser's folders by what they sound like, as in the Nebula panel: each one's kind, and its length in seconds, hits, pitch in Hz, brightness (the middle of its spectrum in Hz) and noisiness (0-1)", &[SOUND_KIND, FIND, MOST], sounds),
        reads("similar_files", "the files in the browser's folders that sound most like a sample there, or look most like a video, the most alike first; `off` is how far off they are, under about 0.5 much the same", &[SIMILAR_TO, MOST], similar_files),
        reads("dx7_voices", "the voices in a DX7's file (.syx), for device_content fm_voice", &[super::PATH], |_, _, args| {
            Ok(json!({ "voices": voices(args)?.iter().map(|v| v.name.trim()).collect::<Vec<_>>() }).into())
        }),
        reads("script_language", "how a Script (notes), an Audio Script (an effect) or an Instrument Script (an instrument) is written, and all that may be used in one", &[SCRIPT_OF], |_, _, args| {
            let language = written_in(args)?;
            Ok(json!({ "language": "Luau", "device": language.device(), "guide": language.guide(), "definitions": language.definitions() }).into())
        }),
        reads("script_examples", "whole scripts to learn from and start with: the presets there are", &[SCRIPT_OF, FIND], script_examples),
        reads("projects", "the projects that are open, a tab each", &[], projects),
        reads("audio_inputs", "the device mms records from and what a track's input can be", &[], audio_inputs),
        reads("audio_sources", "what in the project sound can be taken from, for a track's input or a device's key: the tracks, and in each what goes into its devices, what comes after its fader, its devices, their outputs and chains. What has no key is there for what is in it", &[INPUT_OF, KEY_OF], audio_sources),
        reads("midi_inputs", "the MIDI devices, and whether mms listens to them", &[], midi_inputs),
        reads("settings", "mms's settings, and those of the project", &[], settings),
        reads("themes", "the colour themes", &[], themes),
        reads("shortcuts", "every action with a keyboard shortcut", &[], shortcuts),
        reads("layouts", "the layouts of the window and the panels in each", &[], layouts),
    ],
};

const REGION: Param = Param::new("region", Kind::Numbers(&["x", "y", "width", "height"]), "Only this part of the window, in points from its top left corner");
const ALL_PIXELS: Param = Param::new("all_pixels", Kind::Flag, "Every pixel the screen has, for small things. Without it what is at x, y in the picture is at x, y for the input tool");
const SAVE_TO: Param = Param::new("path", Kind::Text, "Writes the PNG there too, for others to see: a file's whole path");

pub static SCREENSHOT: Tool<Run> = Tool {
    name: "screenshot",
    title: "Screenshot",
    about: "Gives a picture of mms's window as it is now.",
    open: false,
    actions: &[reads("", "", &[REGION, ALL_PIXELS, SAVE_TO], screenshot)],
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
            "resting": d.enabled && self.session.resting.contains(&d.id),
            "stands_in_for": d.stands_in_for.map(|o| o.0),
            "not_needed_here": d.stands_in_for.is_some() && !d.on(),
            "on_output": d.branch.map(|b| json!({ "device": b.source.0, "output": b.output + 1 })),
            "key_input": d.sidechain.map(|s| s.key()),
            "preset": d.preset,
            "editor_open": plugins.editor_open(d.id) || self.session.synth_editors.contains(&d.id),
            "editor_window": self.session.standing.get(&(d.id, None)).filter(|s| s.stays()).map(|s| json!({ "pinned": s.pinned, "collapsed": s.collapsed })),
            "error": plugins.error(d.id),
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

fn state(app: &mut App, _: &egui::Context, _: &Args) -> Did {
    let (s, p) = (&app.session, &app.project);
    let t = &s.transport;
    let selection = &s.selection;
    let ids = |ids: &std::collections::BTreeSet<crate::model::Uid>| ids.iter().map(|i| i.0).collect::<Vec<_>>();
    let audio = match &app.audio.status {
        Some(status) => json!({ "host": status.host, "sample_rate": status.sample_rate, "load_percent": (app.audio.load() * 100.0).round(), "dropouts": app.audio.xruns() }),
        None if app.audio.is_opening() => json!({ "opening": true }),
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
        "bouncing": app.bounce.is_some(),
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

fn clips(app: &mut App, _: &egui::Context, args: &Args) -> Did {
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
            "fades": Some([round(c.fades().0), round(c.fades().1)]).filter(|f| *f != [0.0, 0.0]),
            "end_fades": Some([round(c.end_fades().0), round(c.end_fades().1)]).filter(|f| c.active_loop().is_some() && *f != [0.0, 0.0]),
            "gain_db": c.gain_db(None).map(|db| round(db)).filter(|db| *db != 0.0),
            "holds": content(c),
        })
    });
    // An empty list is an answer.
    Ok(json!({ "clips": clips.map(told).collect::<Vec<_>>() }).into())
}

pub(super) fn midi(clip: &Clip) -> Result<&crate::model::MidiData, String> {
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

fn notes(app: &mut App, _: &egui::Context, args: &Args) -> Did {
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

fn played(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let clip = app.clip_at(args)?;
    midi(clip)?;
    Ok(json!({ "notes": clip.laid_notes(&|_| true).iter().map(|n| told(note(n))).collect::<Vec<_>>() }).into())
}

fn layers(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    use crate::model::note_ops::LayerKind;
    let layers = midi(app.clip_at(args)?)?.layers.iter().map(|l| {
        let s = &l.settings;
        let settings = match l.kind {
            LayerKind::Quantize => json!({ "strength": s.strength, "ends": s.ends, "pattern": s.pattern.key(), "accent": s.accent }),
            LayerKind::Arpeggiate => json!({ "direction": s.direction.key(), "octaves": s.octaves, "gate": s.gate }),
            LayerKind::Slice => json!({ "gate": s.gate }),
            LayerKind::Legato => json!({ "gap": s.gap }),
            LayerKind::Slide => json!({ "glide": s.glide }),
            LayerKind::Strum => json!({ "spread": s.spread, "direction": s.direction.key(), "ramp": s.ramp }),
            LayerKind::Humanize => json!({ "velocity": s.velocity, "pan": s.pan, "pressure": s.pressure, "timbre": s.timbre, "seed": s.seed }),
        };
        json!({ "kind": l.kind.key(), "start": round(l.start), "end": round(l.end), "grid": l.grid, "on": l.enabled, "settings": settings })
    });
    Ok(json!({ "layers": layers.collect::<Vec<_>>() }).into())
}

fn slices(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let slices = app.clip_at(args)?.content.slices();
    let list = slices.iter().map(|s| {
        json!({
            "id": s.id,
            "start": round(s.start),
            "length": round(s.length),
            "source": round(s.source),
            "reversed": s.reversed,
            "fades": Some([round(s.fade_in), round(s.fade_out)]).filter(|f| *f != [0.0, 0.0]),
            "gain_db": Some(round(crate::model::gain::db(s.gain))).filter(|db| *db != 0.0),
            "crossfade_in": Some(round(slices.crossfade_in(s.id))).filter(|c| *c > 0.0),
        })
    });
    let list: Vec<Value> = list.map(told).collect();
    let extent = (!list.is_empty()).then(|| [round(slices.extent.0), round(slices.extent.1)]);
    Ok(json!({ "slices": list, "original": extent }).into())
}

fn takes(app: &mut App, _: &egui::Context, args: &Args) -> Did {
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

fn markers(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let list = |markers: &[WarpMarker]| markers.iter().map(|m| json!({ "id": m.id, "beat": round(m.beat), "source": round(m.source) })).collect::<Vec<_>>();
    Ok(match &app.clip_at(args)?.content {
        ClipContent::Audio(m) | ClipContent::Video(m) => {
            json!({ "mode": m.stretch.key(), "picture": m.picture.key(), "stretched": m.stretched(), "file_tempo": m.tempo.map(round), "markers": list(&m.markers) }).into()
        }
        ClipContent::Animation(d) => json!({ "stretched": d.warped(), "markers": list(&d.markers) }).into(),
        ClipContent::Midi(_) => return Err("a MIDI clip isn't stretched".into()),
    })
}

fn transients(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let found = super::hits_of(app, args)?;
    Ok(json!({ "seconds": found.iter().map(|t| round(*t)).collect::<Vec<_>>() }).into())
}

fn sung(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let melody = super::arrange::melody_of(app, args)?;
    let (id, take) = (app.clip_at(args)?.id, args.get("take").unwrap_or(0));
    let plain = crate::model::PitchEdit::default();
    let set = |v: f64, plain: f64| (v != plain).then(|| round(v));
    let notes = super::arrange::sung(app, id, take, &melody).into_iter().map(|(n, at)| {
        told(json!({
            // Never before it, for the note to be found by it.
            "start": round((n.start * 1e4).ceil() / 1e4),
            "end": round(n.end),
            "content_beat": at.map(round),
            "sung": round(n.pitch),
            "pitch": round(n.out()),
            "drift": set(n.edit.drift, plain.drift),
            "vibrato": set(n.edit.vibrato, plain.vibrato),
            "formant": set(n.edit.formant, plain.formant),
            "gain": set(n.edit.gain, plain.gain),
        }))
    });
    Ok(json!({ "notes": notes.collect::<Vec<_>>() }).into())
}

fn beat_grid(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let path = app.media_at(args)?;
    let grid = app.video.beat_grid(&path).ok_or(ANALYSING)?.ok_or("no steady tempo found")?;
    Ok(json!({ "bpm": round(grid.bpm), "steady": grid.steady, "first_downbeat": grid.downbeat(app.project.beats_per_bar as usize), "beats": grid.beats.iter().map(|b| round(*b)).collect::<Vec<_>>() }).into())
}

fn flow(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    use crate::media_cache::Flow;
    if !matches!(app.clip_at(args)?.content, ClipContent::Video(_)) {
        return Err("not a video clip".into());
    }
    let path = app.media_at(args)?;
    Ok(match app.video.flow(&path) {
        Flow::Ready(file) => json!({ "ready": file }),
        Flow::Rendering(done) => json!({ "percent": (done * 100.0).round() }),
        Flow::Failed(why) => json!({ "failed": why }),
    }
    .into())
}

fn frames(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let ClipContent::Animation(d) = &app.clip_at(args)?.content else { return Err("not an animation clip".into()) };
    Ok(json!({ "frames": d.frames.iter().map(|f| json!({ "beat": round(f.beat), "strokes": f.strokes.len() })).collect::<Vec<_>>() }).into())
}

fn params(app: &mut App, _: &egui::Context, args: &Args) -> Did {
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

fn modulators(app: &mut App, _: &egui::Context, args: &Args) -> Did {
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

/// The most presets told of at once: a plugin can have thousands.
const MOST_PRESETS: usize = 200;

fn presets(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let (_, owner) = super::sound::presets_of(app, args)?;
    let (_, d) = app.device_at(args)?;
    let find = args.get::<String>("find").unwrap_or_default().to_lowercase();
    let all = crate::presets::listed(&owner);
    let found: Vec<&crate::presets::Preset> = all.iter().filter(|p| p.name.to_lowercase().contains(&find)).collect();
    let looking = if let crate::presets::Owner::Plugin(format, id) = &owner { crate::plugin::offered::of(*format, id).1 } else { false };
    let list: Vec<Value> = found.iter().take(MOST_PRESETS).map(|p| told(json!({ "name": p.name, "about": p.description, "file": p.path }))).collect();
    Ok(told(json!({ "on": d.preset, "changed_since": (d.preset.is_some() && d.plugin.is_none()).then(|| crate::presets::edited(d)), "presets": list, "more": (found.len() > MOST_PRESETS).then(|| found.len() - MOST_PRESETS), "still_looking_for_the_plugins": looking.then_some(true) })).into())
}

/// Which kind of script is asked about.
const SCRIPT_OF: Param = Param::new("of", Kind::Choice(|| Language::ALL.iter().map(|l| l.device()).collect()), "The device it is for; a Script without it");

fn written_in(args: &Args) -> Result<Language, String> {
    Ok(args.get::<String>("of").and_then(|of| Language::of(&of)).unwrap_or(Language::Notes))
}

fn script_examples(_: &mut App, _: &egui::Context, args: &Args) -> Did {
    let find = args.get::<String>("find").unwrap_or_default().to_lowercase();
    let device = written_in(args)?.device();
    let all = crate::presets::list(&crate::presets::Owner::of(&crate::model::Device::create(device, crate::model::Uid(0)).ok_or("there is no such device")?));
    let found = all.iter().filter(|p| p.name.to_lowercase().contains(&find));
    Ok(json!({ "examples": found.map(|p| told(json!({ "name": p.name, "about": p.description, "script": p.script.as_ref().map(|s| &*s.text) }))).collect::<Vec<_>>() }).into())
}

/// The most notes told of at once.
const MOST_NOTES: usize = 500;

fn plays(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let (_, d) = app.device_at(args)?;
    if d.kind != crate::model::DeviceKind::NoteFx {
        return Err("only a note effect gives notes".into());
    }
    let (start, end) = app.notes_range(super::sound::stretch(args)?);
    let mut all = crate::audio::noted::notes(&app.project, d.id, start, end);
    all.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.pitch.cmp(&b.pitch)));
    let list = all.iter().take(MOST_NOTES).map(|n| json!({ "start": round(start + n.start), "pitch": note_name(n.pitch), "length": round(n.length), "velocity": round(n.velocity) }));
    Ok(told(json!({ "from": start, "to": end, "count": all.len(), "notes": list.collect::<Vec<_>>(), "more": all.len() > MOST_NOTES })).into())
}

fn outputs(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let (track, d) = app.device_at(args)?;
    let index = track.devices.iter().position(|x| x.id == d.id).unwrap_or_default();
    let mix = d.output_mix();
    let heard = track.heard_outputs(index, app.session.transport.playhead);
    let list = track.listed_outputs(index).into_iter().map(|(output, name, on)| {
        let switch = |param: usize| d.params[param].value >= 0.5;
        let branch = crate::model::Branch { source: d.id, output };
        let chain: Vec<Value> = track.chain(Some(branch)).iter().map(|i| json!({ "id": track.devices[*i].id.0, "name": track.devices[*i].name })).collect();
        told(json!({ "output": output + 1, "name": name, "off": !on, "shown": app.session.open_outputs.contains(&branch), "devices": chain,
            "muted": mix.map(|m| switch(m.mute(output))), "soloed": mix.map(|m| switch(m.solo(output))), "unheard": heard.as_ref().map(|h| on && !h[output]) }))
    });
    Ok(json!({ "outputs": list.collect::<Vec<_>>() }).into())
}

fn pattern(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let (_, d) = app.device_at(args)?;
    let pattern = d.pattern.ok_or("this device plays no pattern")?;
    let steps = pattern.playing().iter().map(|s| match d.name.as_str() {
        "Arpeggiator" => json!({ "play": s.play.key(), "velocity": s.velocity, "ratchet": s.ratchet, "semitones": s.semitones() }),
        _ => told(json!({ "note": note_name(s.note), "play": s.play.key(), "accent": s.accent, "slide": s.slide })),
    });
    Ok(json!({ "length": pattern.length, "steps": steps.collect::<Vec<_>>() }).into())
}

/// What is written in the Script given, and what came of it.
pub(super) fn script(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let (_, d) = app.device_at(args)?;
    let script = d.script.as_ref().ok_or("this device has no script")?;
    let made = script.language.make(&script.text);
    let wrong = made.as_ref().as_ref().err().into_iter().flatten().map(|p| json!({ "line": p.line, "at": script.text.get(p.at.clone()), "problem": p.text }));
    let knobs: Vec<&str> = d.params.iter().map(|p| p.name.as_str()).collect();
    let slots = script.slots();
    let samples: Vec<_> = slots.iter().zip(&d.samples).map(|(name, m)| told(json!({ "slot": name, "file": m.as_ref().and_then(|m| m.path.as_ref()).map(|p| p.display().to_string()) }))).collect();
    Ok(told(json!({ "samples": Some(samples).filter(|s| !s.is_empty()), "script": &*script.text, "problems": wrong.collect::<Vec<_>>(), "plays_meanwhile": (script.plays != script.text).then_some(&*script.plays), "knobs": knobs, "milliseconds_late": (script.language != Language::Notes).then(|| round(d.late())) })).into())
}

fn kit(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let kit = app.device_at(args)?.1.kit.as_ref().ok_or("this device has no kit")?;
    let pads = kit.pads.iter().enumerate().map(|(i, p)| told(json!({ "pad": i + 1, "name": p.name, "note": note_name(p.note), "source": p.source.key(), "choke": Some(p.choke).filter(|c| *c > 0), "preset": p.preset })));
    let patterns = kit.patterns.iter().enumerate().map(|(i, p)| {
        let lines = (0..kit.pads.len()).map(|pad| (pad, p.line(pad))).filter(|(_, line)| line.chars().any(|c| c != '.'));
        json!({ "pattern": i + 1, "note": note_name(p.note), "length": p.length, "steps": lines.map(|(pad, line)| json!({ "pad": pad + 1, "steps": line })).collect::<Vec<_>>() })
    });
    Ok(json!({ "pads": pads.collect::<Vec<_>>(), "patterns": patterns.collect::<Vec<_>>() }).into())
}

fn zones(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let device = args.need(super::DEVICE.name)?;
    let sampler = app.device_at(args)?.1.sampler.clone().ok_or("this device has no zones")?;
    let asked = app.session.sampler_asked.iter().chain(&app.session.sampler_loading).filter(|a| a.device == device).count();
    let loading = asked + crate::audio::sampler::waiting(&sampler, &mut app.video);
    let zones = sampler.zones.iter().map(|z| {
        let file = z.media.as_ref().and_then(|m| m.path.as_deref());
        zone(z, file.and_then(|path| app.video.sample_error(path)))
    });
    let zones: Vec<Value> = zones.collect();
    let s = &sampler.slicing;
    let sliced = s.media.as_ref().and_then(|m| m.path.as_deref()).map(|file| {
        let slices = crate::audio::sampler::cuts(s, &mut app.video).into_iter().enumerate();
        let slices = slices.map(|(n, [start, end])| json!({ "key": note_name(s.first.saturating_add(n as u8)), "start": round(start), "end": round(end) }));
        json!({ "file": file, "cuts": s.cuts.key(), "sensitivity": round(s.sensitivity), "parts": s.parts, "whole_slices": s.whole, "gain": other(round(s.gain), 0.0), "slices": slices.collect::<Vec<_>>() })
    });
    Ok(told(json!({ "plays": if sampler.slices { "slices" } else { "zones" }, "loading": Some(loading).filter(|n| *n > 0), "zones": zones, "loop": sliced })).into())
}

/// What something `is`, where it isn't as on a new one.
fn other<T: PartialEq + serde::Serialize>(is: T, new: T) -> Option<T> {
    (is != new).then_some(is)
}

/// What a zone has otherwise than a new one, by what the sampler tool sets it with.
fn zone(z: &Zone, error: Option<String>) -> Value {
    let new = Zone::default();
    told(json!({
        "zone": z.id,
        "name": z.name(),
        "error": error,
        "root": z.root,
        "root_is": note_name(z.root),
        "keys": z.keys,
        "key_fade": other(z.key_fade, new.key_fade),
        "velocities": other(z.velocities, new.velocities),
        "velocity_fade": other(z.velocity_fade, new.velocity_fade),
        "tune": other(round(z.tune), 0.0),
        "tracking": other(round(z.track), round(new.track)),
        "gain": other(round(z.gain), 0.0),
        "pan": other(round(z.pan), 0.0),
        "start": other(round(z.start), 0.0),
        "end": z.end.map(round),
        "loop": other(z.looping.key(), new.looping.key()),
        "loop_start": other(round(z.loop_start), 0.0),
        "loop_end": z.loop_end.map(round),
        "loop_fade": other(round(z.loop_fade), 0.0),
        "robin": other(z.robin, 0),
        "choke": other(z.choke, 0),
        "play": other(z.play.key(), new.play.key()),
    }))
}

fn mask(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    use crate::model::mask::{POINT_CURVE, POINT_X, POINT_Y, point};
    let (track, d) = app.device_at(args)?;
    if !d.is_mask() {
        return Err(format!("device {} is no Mask but {}", d.id.0, d.name));
    }
    let points = (0..track.mask_points(d.id)).map(|k| {
        let at = |field: usize| round(track.device_value(d.id, point(k, field), app.session.transport.playhead));
        json!({ "number": k + 1, "x": at(POINT_X), "y": at(POINT_Y), "curve": at(POINT_CURVE) })
    });
    Ok(json!({ "points": points.collect::<Vec<_>>() }).into())
}

/// The voices in the DX7's file that is given.
pub(super) fn voices(args: &Args) -> Result<Vec<crate::model::dx7::Voice>, String> {
    let path: std::path::PathBuf = args.need("path")?;
    let file = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    crate::model::dx7::read(&file)
}

fn cycle(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let d = app.device_at(args)?.1;
    let told_of = |c: &crate::model::Cycle, own: bool| json!({ "length": c.length, "length_is": own.then(|| crate::model::mod_length_label(c.length, app.project.beats_per_bar)), "points": points(&c.points) });
    if !d.shapes.is_empty() {
        let shapes = crate::model::shaper::Part::ALL.into_iter().zip(&d.shapes).map(|(part, c)| (part.key().to_string(), told_of(c, true)));
        return Ok(Value::Object(shapes.collect()).into());
    }
    let cycle = d.cycle.as_ref().ok_or("the device has no cycle (only Time does), no shapes (only a Shaper does) and no curve (only a Ducker does)")?;
    Ok(told(told_of(cycle, d.name != "Ducker")).into())
}

fn inputs(app: &mut App, _: &egui::Context, args: &Args) -> Did {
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

fn sections(app: &mut App, _: &egui::Context, _: &Args) -> Did {
    Ok(json!({ "sections": app.project.meters().iter().map(section).collect::<Vec<_>>() }).into())
}

fn automation(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let track = app.any_track(args)?;
    let lanes = track.automation.iter().enumerate().map(|(i, l)| json!({ "lane": i, "of": track.param_label(l.target), "points": points(&l.points) }));
    Ok(json!({ "lanes": lanes.collect::<Vec<_>>() }).into())
}

fn value(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let track = app.any_track(args)?;
    let target = app.target(args)?;
    let beat = args.get("beat").unwrap_or(app.session.transport.playhead);
    let of = track.param(target).ok_or("the track has no such parameter")?;
    let value = track.live_value(target, beat).unwrap_or(of.value);
    Ok(json!({ "beat": round(beat), "value": round(value), "is": of.format(value) }).into())
}

fn history(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    app.settle_preset();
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

fn bank(app: &mut App, _: &egui::Context, _: &Args) -> Did {
    let entries = app.project.bank.iter().map(|e| {
        let track = app.project.track(e.track);
        told(json!({ "id": e.id().0, "kind": clip_kind(&e.clip), "name": e.clip.name, "length": round(e.clip.length), "track": track.map(|t| t.id.0), "deleted_track": e.track_name.as_ref().filter(|_| track.is_none()), "holds": content(&e.clip) }))
    });
    Ok(json!({ "clips": entries.collect::<Vec<_>>() }).into())
}

fn launcher(app: &mut App, _: &egui::Context, _: &Args) -> Did {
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

fn meters(app: &mut App, _: &egui::Context, _: &Args) -> Did {
    let panel = &app.session.meters_panel;
    if !panel.measuring_now {
        return Err("the Meters panel isn't shown, so nothing is measured (panels place)".into());
    }
    let mut out = told(panel.told(&app.project));
    out["sections"] = crate::ui::meters::Section::shown().into_iter().map(|s| s.key()).collect();
    Ok(out.into())
}

fn scope(app: &mut App, _: &egui::Context, _: &Args) -> Did {
    use crate::ui::scope::{LENGTHS, devices};
    let panel = &app.session.scope_panel;
    let [from, to] = panel.seen(&app.project);
    let swings = |id: Uid| round(panel.traces.lines.get(&id).map_or(0.0, |line| line.swing()));
    let sounds = devices(&app.project).into_iter().map(|(id, track, _)| json!({ "device": id.0, "track": track, "hidden": panel.hidden.contains(&id), "swings": swings(id) }));
    Ok(json!({
        "length": LENGTHS[panel.length].0,
        "show": panel.show.label().to_lowercase(),
        "band": panel.band.key(),
        "level": panel.level(),
        "from": from,
        "to": to,
        "milliseconds_in_sight": round((app.project.beats_to_seconds(to - from) * 1000.0) as f32),
        "shown": panel.shown,
        "sounds": sounds.collect::<Vec<_>>(),
        "sum_swings": swings(crate::audio::scope::SUM),
    })
    .into())
}

fn devices(_: &mut App, _: &egui::Context, _: &Args) -> Did {
    let kinds = DeviceKind::ALL.into_iter().map(|kind| (kind.key().to_string(), json!(Device::catalog(kind))));
    Ok(Value::Object(kinds.collect()).into())
}

fn plugins(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let find = args.get::<String>("find").unwrap_or_default().to_lowercase();
    let found = app.session.plugin_list.iter().filter(|p| p.name.to_lowercase().contains(&find) || p.vendor.to_lowercase().contains(&find));
    let list = found.map(|p| {
        // An Audio Unit is in no file mms knows of.
        json!({ "name": p.name, "vendor": p.vendor, "format": p.format.key(), "kind": p.kind().key(), "file": (p.format != PluginFormat::Au).then_some(&p.path) })
    });
    Ok(json!({ "plugins": list.map(told).collect::<Vec<_>>(), "scanning": app.session.scanning_plugins }).into())
}

fn missing_plugins(app: &mut App, _: &egui::Context, _: &Args) -> Did {
    let list = app.session.multiplayer.missing.iter().map(|m| told(json!({ "name": m.name, "devices": m.devices.iter().map(|d| d.0).collect::<Vec<_>>(), "tracks": m.tracks, "played_by": m.stand_in })));
    Ok(json!({ "plugins": list.collect::<Vec<_>>() }).into())
}

fn files(app: &mut App, _: &egui::Context, args: &Args) -> Did {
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

/// What the Nebula knows of the browser's files, which has it find out; and how many it doesn't yet.
fn nebula(app: &mut App) -> (std::sync::Arc<Cloud>, Value) {
    let folders = crate::config::settings().browser_folders;
    if !app.nebula.nebula.looks_in(&folders) {
        app.nebula.nebula.look(&folders);
    }
    let cloud = app.nebula.nebula.cloud();
    let analysing = if cloud.looking { json!("all") } else { json!(Some(cloud.left).filter(|left| *left > 0)) };
    (cloud, analysing)
}

fn sound(known: &Known) -> Value {
    let mut out = json!({ "path": known.entry.path, "kind": known.kind.key() });
    if let Nature::Sound(s) = &known.nature {
        out["length"] = round(s.length).into();
        out["hits"] = s.hits.into();
        out["pitch"] = json!(Some(round(s.pitch)).filter(|_| s.tone > 0.6));
        out["brightness"] = s.center.round().into();
        out["noise"] = round(s.noise).into();
    }
    out
}

pub(super) fn sounds_in(cloud: &Cloud, kind: Option<Sort>, find: &str) -> Vec<Value> {
    cloud.stars.iter().map(|s| &*s.of).filter(|k| kind.is_none_or(|kind| k.kind == kind) && k.entry.has(find)).map(sound).collect()
}

/// The files most like the one at `path`; None if that isn't among them.
pub(super) fn similar_in(cloud: &Cloud, path: &Path, count: usize) -> Option<Vec<Value>> {
    let alike = cloud.alike(cloud.find(path)?, count).into_iter().map(|(i, off)| {
        let mut out = sound(&cloud.stars[i].of);
        out["off"] = round(off).into();
        out
    });
    Some(alike.collect())
}

fn sounds(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let (cloud, analysing) = nebula(app);
    let kind = args.get::<String>("kind").and_then(|k| Sort::from_key(&k));
    let mut files = sounds_in(&cloud, kind, &args.get::<String>("find").unwrap_or_default().to_lowercase());
    let found = files.len();
    files.truncate(args.get("count").unwrap_or(FEW));
    Ok(told(json!({ "files": files, "found": found, "still_analysing": analysing })).into())
}

fn similar_files(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let (cloud, analysing) = nebula(app);
    let path: std::path::PathBuf = args.need("path")?;
    let Some(files) = similar_in(&cloud, &path, args.get("count").unwrap_or(FEW)) else {
        return Err(match cloud.unread.iter().find(|(p, _)| *p == path) {
            Some((_, why)) => format!("{} can't be read: {why}", path.display()),
            None if !analysing.is_null() => ANALYSING.into(),
            None => format!("no sample or video {} in the browser's folders (settings add_folder adds one)", path.display()),
        });
    };
    Ok(told(json!({ "files": files, "still_analysing": analysing })).into())
}

fn projects(app: &mut App, _: &egui::Context, _: &Args) -> Did {
    let tabs = app.project_tabs().into_iter().enumerate().map(|(i, t)| told(json!({ "tab": i + 1, "name": t.name, "path": t.path, "unsaved_changes": t.dirty, "in_front": i == app.front })));
    Ok(json!({ "projects": tabs.collect::<Vec<_>>() }).into())
}

fn audio_inputs(app: &mut App, _: &egui::Context, _: &Args) -> Did {
    let inputs = app.audio.inputs();
    let channels = if inputs.device.is_some() { inputs.channels } else { 0 };
    let video = app.video.captures.offered();
    let pictures = crate::model::TrackInput::video_choices(video.screens, &video.windows);
    let choices: Vec<String> = crate::model::TrackInput::choices(channels, inputs.system.is_ok(), &inputs.programs).iter().chain(&pictures).map(|i| i.key()).collect();
    let errors: Vec<Value> = video.errors.iter().map(|(input, e)| json!({ "input": input.key(), "error": e })).collect();
    let hint = |silent: bool, system| silent.then(|| crate::audio::silence_hint(system));
    Ok(told(json!({
        "device": inputs.device,
        "channels": inputs.channels,
        "recording_from_it": inputs.open,
        "error": inputs.error,
        "hint": hint(inputs.silent, false),
        "system_sound": { "can_be_recorded": inputs.system.is_ok(), "why_not": inputs.system.as_ref().err(), "recording_it": inputs.system_open, "hint": hint(inputs.system_silent, true) },
        "programs": { "playing": inputs.programs, "error": inputs.program_error },
        "screens_and_windows": { "screens": video.screens, "windows": video.windows, "why_not": video.why_not, "errors": errors },
        "track_inputs": choices,
    }))
    .into())
}

fn audio_sources(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    let outlets = match args.get::<u64>(INPUT_OF.name) {
        _ if args.raw(KEY_OF.name).is_some() => {
            let (track, device) = app.device_at(args)?;
            app.project.key_sources(track.id).of(device.id).cloned().collect()
        }
        Some(id) => app.project.input_sources(app.project.track_index(Uid(id)).ok_or_else(|| format!("no track {id} (get_state lists them)"))?),
        None => app.project.outlets(),
    };
    // One that can't be picked itself is there for what is in it.
    fn listed(outlets: &[Outlet]) -> Value {
        outlets.iter().map(|o| json!({ "name": o.name, "key": o.offered.then(|| o.source.key()), "within": listed(&o.within) })).collect()
    }
    Ok(json!({ "sources": told(listed(&outlets)) }).into())
}

fn midi_inputs(app: &mut App, _: &egui::Context, _: &Args) -> Did {
    let ports = app.midi.ports.iter().map(|p| json!({ "name": p.name, "on": p.enabled, "connected": p.connected }));
    Ok(told(json!({ "ports": ports.collect::<Vec<_>>(), "error": app.midi.error, "mpe": app.midi.mpe(), "events_so_far": app.midi.activity() })).into())
}

fn settings(app: &mut App, _: &egui::Context, _: &Args) -> Did {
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
            "device_sort": c.device_sort.key(),
            "clip_opacity": (c.clip_opacity * 100.0).round(),
            "oversampling": c.oversampling.key(),
            "render_oversampling": c.render_oversampling.key(),
            "audio_threads": c.audio_threads,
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

fn themes(_: &mut App, _: &egui::Context, _: &Args) -> Did {
    let list = crate::ui::theme::themes().into_iter().map(|(name, theme)| told(json!({ "name": name, "dark": theme.as_ref().is_ok_and(|t| t.dark), "error": theme.err() })));
    Ok(json!({ "on": crate::ui::theme::name(), "themes": list.collect::<Vec<_>>() }).into())
}

fn shortcuts(_: &mut App, _: &egui::Context, _: &Args) -> Did {
    let list = crate::keymap::specs().iter().map(|s| json!({ "shortcut": s.id, "does": s.label, "keys": crate::keymap::text(s.action) }));
    Ok(json!({ "shortcuts": list.map(told).collect::<Vec<_>>() }).into())
}

fn layouts(app: &mut App, _: &egui::Context, _: &Args) -> Did {
    let layouts = &app.session.layouts;
    let list = layouts.list.iter().enumerate().map(|(i, l)| {
        let panels = |slots: &[crate::ui::layout::Slot]| slots.iter().map(|s| s.panel.key()).collect::<Vec<_>>();
        let docked = [&l.left, &l.right, &l.top, &l.bottom, &l.center].into_iter().flatten();
        let shares: serde_json::Map<_, _> = docked.filter(|s| s.share != 1.0).map(|s| (s.panel.key(), json!(round(s.share)))).collect();
        told(json!({
            "name": l.name,
            "on": i == layouts.current,
            "left": panels(&l.left),
            "right": panels(&l.right),
            "top": panels(&l.top),
            "bottom": panels(&l.bottom),
            "center": panels(&l.center),
            "sizes": { "left": round(l.left_width), "right": round(l.right_width), "top": round(l.top_height), "bottom": round(l.bottom_height) },
            "shares": shares,
            "windows": l.windows.iter().map(|w| told(json!({ "panel": w.panel.key(), "hidden": w.hidden, "pinned": w.standing.pinned, "collapsed": w.standing.collapsed }))).collect::<Vec<_>>(),
        }))
    });
    let tabbed = app.session.tabbed_panels.iter().map(|t| json!({ "name": t.name, "views": t.tabs.iter().map(|v| v.key()).collect::<Vec<_>>() }));
    Ok(json!({ "layouts": list.collect::<Vec<_>>(), "tabbed_panels": tabbed.collect::<Vec<_>>() }).into())
}

fn screenshot(_: &mut App, ctx: &egui::Context, args: &Args) -> Did {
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
            crate::picture::write_png(path, &picture)?;
        }
        let at = [part.left() / points, part.top() / points, part.width() / points, part.height() / points].map(round);
        let value = told(json!({ "shows": at, "pixels_per_point": round(points / shrink), "path": path }));
        Ok(Answer { value, picture: Some(crate::picture::png(&picture)?) })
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
