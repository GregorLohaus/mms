//! The tools as a whole, and used by an agent on an app that has no window.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eframe::egui;
use serde_json::{Value, json};

use super::*;
use crate::history::History;
use crate::mcp::server::{Address, listed};
use crate::mcp::tests::{ask, call, found};
use crate::mcp::tool::readme;
use crate::plugin::PluginEvent;

/// An app with a new project, which makes no sound and shows nothing.
struct Quiet {
    app: App,
    ctx: egui::Context,
}

impl Quiet {
    fn new() -> Self {
        let ctx = egui::Context::default();
        let mut app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()), None);
        app.new_document();
        Self { app, ctx }
    }

    /// What a call gives, or why it doesn't.
    fn call(&mut self, tool: &str, given: Value) -> Result<Value, String> {
        let Value::Object(given) = given else { unreachable!() };
        match self.app.call_tool(&self.ctx, tool, given, "tester")?.1 {
            Reply::Now(answer) => Ok(answer.value),
            Reply::Look(_) => Ok(json!("a picture")),
            Reply::Input(batches) => Ok(json!(batches.len())),
            // In tests a plugin is loaded at once.
            Reply::Landed(id) => {
                let (landed, done) = crate::ui::devices::land(&mut self.app.project, &mut self.app.session, &mut self.app.audio.plugins).expect("a plugin that has loaded");
                assert_eq!(landed, id);
                done.map(|()| json!({ "device": id.0 }))
            }
        }
    }

    fn get(&mut self, tool: &str, given: Value) -> Value {
        self.call(tool, given.clone()).unwrap_or_else(|e| panic!("{tool} {given}: {e}"))
    }

    /// Ends a frame as the app does: what was changed in it becomes a step of the history.
    fn end_frame(&mut self) {
        self.app.settle_preset();
        let label = self.app.session.action_label.take();
        self.app.history.commit(&mut self.app.project, &self.app.session.selection, false, label);
    }

    /// Does something that changes the project in a frame of its own. That is to be one step to
    /// undo, called `step`, which leads back to the project as it was and forth again.
    fn step(&mut self, tool: &str, given: Value, step: &str) -> Value {
        self.end_frame();
        let (before, steps) = (self.app.project.clone(), self.app.history.entries().len());
        let gives = self.get(tool, given);
        self.end_frame();
        let after = self.app.project.clone();
        let labels: Vec<&str> = self.app.history.entries()[steps..].iter().map(|e| e.label.as_str()).collect();
        assert_eq!(labels, [step]);
        self.get("edit", json!({ "action": "undo" }));
        assert!(self.app.project == before, "{step} is undone");
        self.get("edit", json!({ "action": "redo" }));
        assert!(self.app.project == after, "{step} is redone");
        gives
    }
}

#[test]
fn an_output_is_muted_by_its_parameter_and_told_so() {
    let mut mms = Quiet::new();
    let track = mms.app.project.tracks[0].id.0;
    let layer = mms.get("devices", json!({ "action": "add", "track": track, "name": "Audio Layer" }))["device"].clone();
    let index = |mms: &mut Quiet, name: &str| mms.get("get_device", json!({ "action": "params", "device": layer, "find": name }))["params"][0]["index"].clone();
    let told = |mms: &mut Quiet| {
        let outputs = mms.get("get_device", json!({ "action": "outputs", "device": layer }))["outputs"].clone();
        ["muted", "soloed", "unheard"].map(|what| [0, 1].map(|k| outputs[k][what] == true))
    };
    let (mute, solo) = (index(&mut mms, "Layer 1 Mute"), index(&mut mms, "Layer 1 Solo"));
    assert_eq!(told(&mut mms), [[false; 2]; 3]);
    mms.step("devices", json!({ "action": "set_param", "device": layer, "param": mute, "value": 1 }), "Set Layer 1 Mute");
    assert_eq!(told(&mut mms), [[true, false], [false; 2], [true, false]]);
    mms.step("devices", json!({ "action": "set_param", "device": layer, "param": solo, "value": 1 }), "Set Layer 1 Solo");
    assert_eq!(told(&mut mms), [[true, false], [true, false], [true, true]]);
}

#[test]
fn a_device_is_replaced_by_another_of_its_kind() {
    let mut mms = Quiet::new();
    let track = mms.app.project.tracks[0].id.0;
    let split = mms.get("devices", json!({ "action": "add", "track": track, "name": "Band Split" }))["device"].clone();
    let delay = mms.get("devices", json!({ "action": "add", "track": track, "name": "Delay", "output_of": split, "output": 1 }))["device"].clone();
    assert!(mms.call("devices", json!({ "action": "replace", "device": split, "name": "Polysynth" })).unwrap_err().contains("kind"));
    assert!(mms.call("devices", json!({ "action": "replace", "device": delay, "name": "Audio Layer" })).is_err());
    assert!(mms.call("devices", json!({ "action": "replace_with_plugin", "device": delay, "plugin": "Nowhere" })).is_err());
    let layer = mms.step("devices", json!({ "action": "replace", "device": split, "name": "Audio Layer" }), "Replace Band Split with Audio Layer")["device"].clone();
    let devices = &mms.app.project.tracks[0].devices;
    assert_eq!((json!(devices[0].id.0), devices[0].name.as_str()), (layer, "Audio Layer"));
    assert_eq!((json!(devices[1].id.0), devices[1].branch), (delay, Some(crate::model::Branch { source: devices[0].id, output: 0 })));
}

#[test]
fn every_tool_is_as_agents_and_their_makers_want_it() {
    let names: BTreeSet<&str> = TOOLS.iter().map(|t| t.name).collect();
    assert_eq!(names.len(), TOOLS.len());
    let plain = |name: &str| !name.is_empty() && name.len() < 40 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    for tool in TOOLS {
        assert!(plain(tool.name), "{}", tool.name);
        let mut kinds: BTreeMap<&str, Value> = BTreeMap::new();
        let mut actions = BTreeSet::new();
        for action in tool.actions {
            let called = format!("{} {}", tool.name, action.name);
            assert!(actions.insert(action.name), "{called} is there twice");
            assert!(plain(action.name) || (action.name.is_empty() && tool.actions.len() == 1), "{called}");
            assert!(!action.about.ends_with('.') || action.name.is_empty(), "{called} says it without a full stop, as others do");
            let mut taken = BTreeSet::new();
            for param in action.takes {
                assert!(plain(param.name) && param.name != "action", "{called} {}", param.name);
                assert!(taken.insert(param.name), "{called} takes {} twice", param.name);
                // Agents are told once in a tool what it is, but for how low and high it goes.
                let mut kind = param.kind.schema();
                kind.as_object_mut().unwrap().retain(|k, _| !["minimum", "maximum"].contains(&k.as_str()));
                assert_eq!(kinds.entry(param.name).or_insert_with(|| kind.clone()), &kind, "{called}: {} is something else in the same tool", param.name);
            }
        }
    }
}

/// Agents have the list in mind all the time, so it is to stay short.
#[test]
fn the_list_of_tools_is_short_enough_to_keep_in_mind() {
    let tools = listed(TOOLS);
    let size = serde_json::to_string(&tools).unwrap().len();
    println!("{} tools, {} actions, {size} bytes", tools.len(), TOOLS.iter().map(|t| t.actions.len()).sum::<usize>());
    assert!(tools.len() <= 40 && size < 100_000, "{} tools in {size} bytes", tools.len());
}

const LIST: (&str, &str) = ("<!-- The tools: written by a test, see src/app/tools/mod.rs -->\n", "\n<!-- The end of the tools -->");

#[test]
fn readme_lists_the_tools() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/README.md");
    let text = std::fs::read_to_string(path).unwrap();
    let start = text.find(LIST.0).expect("the README has a place for them") + LIST.0.len();
    let end = start + text[start..].find(LIST.1).unwrap();
    let list = readme(TOOLS);
    if text[start..end] != list {
        if std::env::var_os("MMS_WRITE_README").is_some() {
            std::fs::write(path, [&text[..start], &list, &text[end..]].concat()).unwrap();
        } else {
            panic!("The README's list of tools is another: run this test with MMS_WRITE_README=1");
        }
    }
}

#[test]
fn an_agent_makes_a_song_with_the_tools() {
    let mut mms = Quiet::new();
    let state = mms.get("get_state", json!({}));
    assert_eq!((&state["transport"]["playing"], &state["tracks"][1]["name"]), (&json!(false), &json!("Track 2")));
    let first = state["tracks"][0]["id"].clone();
    let master = state["master"]["id"].clone();

    let track = mms.get("tracks", json!({ "action": "add", "name": "Lead" }))["track"].clone();
    assert_eq!(mms.app.project.tracks[2].id.0, track, "it is given by its id");
    let synth = mms.get("devices", json!({ "action": "add", "track": track, "name": "Polysynth" }))["device"].clone();
    let params = mms.get("get_device", json!({ "action": "params", "device": synth, "find": "cutoff" }))["params"].clone();
    let cutoff = params[0]["index"].clone();
    let is = mms.get("devices", json!({ "action": "set_param", "device": synth, "param": cutoff, "value": 0.25 }))["is"].clone();
    let after = mms.get("get_device", json!({ "action": "params", "device": synth, "find": "cutoff" }))["params"][0].clone();
    assert_eq!((&after["value"], &after["is"]), (&json!(0.25), &is));

    let clip = mms.get("clips", json!({ "action": "add", "track": track, "kind": "midi", "start": 4, "length": 8 }))["clip"].clone();
    let clips = mms.get("get_clips", json!({ "action": "list", "track": track }));
    assert_eq!(clips["clips"][0]["id"], clip);
    assert_eq!((&clips["clips"][0]["start"], &clips["clips"][0]["kind"]), (&json!(4.0), &json!("midi")));
    assert_eq!(mms.get("get_clips", json!({ "action": "list", "track": first })), json!({ "clips": [] }));

    let lane = mms.get("automation", json!({ "action": "add_lane", "track": track, "target": "param", "target_device": synth, "param": cutoff }))["lane"].clone();
    for (beat, value) in [(0, 0.0), (8, 1.0)] {
        mms.get("automation", json!({ "action": "add_point", "track": track, "lane": lane, "beat": beat, "value": value }));
    }
    mms.get("automation", json!({ "action": "set_point", "track": track, "lane": lane, "point": 0, "shape": "hold" }));
    let lanes = mms.get("get_song", json!({ "action": "automation", "track": track }))["lanes"].clone();
    assert_eq!(lanes[0]["points"], json!([{ "beat": 0.0, "value": 0.0, "shape": "hold" }, { "beat": 8.0, "value": 1.0 }]));
    // The master track is one like the others.
    assert_eq!(mms.get("automation", json!({ "action": "add_lane", "track": master, "target": "volume" }))["lane"], 0);
    assert!(mms.call("tracks", json!({ "action": "select", "track": master })).unwrap_err().contains("master track"));
    let glue = mms.get("devices", json!({ "action": "add", "track": master, "name": "Compressor" }))["device"].clone();
    let limit = mms.get("devices", json!({ "action": "add", "track": master, "name": "Limiter" }))["device"].clone();
    mms.get("devices", json!({ "action": "move", "device": limit, "position": 1 }));
    let on_master = |mms: &mut Quiet| -> Vec<Value> { mms.get("get_state", json!({}))["master"]["devices"].as_array().map_or(Vec::new(), |d| d.iter().map(|d| d["id"].clone()).collect()) };
    assert_eq!(on_master(&mut mms), [limit.clone(), glue.clone()]);
    mms.get("devices", json!({ "action": "remove", "device": limit }));
    assert_eq!(on_master(&mut mms), [glue]);

    let reverb = mms.get("tracks", json!({ "action": "add_return", "name": "Room" }))["track"].clone();
    assert_eq!(mms.get("tracks", json!({ "action": "send", "track": track, "return": reverb, "amount": -12, "taken": "pre" }))["send"], "-12.0 dB pre");
    let state = mms.get("get_state", json!({}));
    let sender = state["tracks"].as_array().unwrap().iter().find(|t| t["id"] == track).unwrap();
    assert_eq!(sender["sends"], json!([{ "return": reverb, "amount": "-12.0 dB", "pre": true }]));
    let sent = json!({ "action": "value", "track": track, "target": "send", "target_return": reverb });
    assert_eq!(mms.get("get_song", sent.clone())["is"], "-12.0 dB");
    assert_eq!(mms.get("automation", json!({ "action": "add_lane", "track": track, "target": "send", "target_return": reverb }))["lane"], 1);
    mms.get("tracks", json!({ "action": "remove", "track": reverb }));
    assert!(mms.call("get_song", sent).is_err());

    mms.get("song", json!({ "action": "scale", "root": "A", "scale": "minor" }));
    mms.get("song", json!({ "action": "time_signature", "beats_per_bar": 3 }));
    let section = mms.get("get_song", json!({ "action": "sections" }))["sections"][0].clone();
    assert_eq!((&section["scale"], &section["beats_per_bar"]), (&json!("A minor"), &json!(3)));

    let wave = json!({ "action": "wavetable", "device": synth, "oscillator": 0, "table": "FM" });
    mms.get("device_content", wave);
    // A modulator follows another track's sound, set as it is told.
    let modulator = mms.get("modulators", json!({ "action": "add", "device": synth }))["modulator"].clone();
    let on = |action: &str, given: serde_json::Value| {
        let mut all = json!({ "action": action, "device": synth, "modulator": modulator });
        all.as_object_mut().unwrap().extend(given.as_object().unwrap().clone());
        all
    };
    mms.get("modulators", on("source", json!({ "source": "audio" })));
    mms.get("modulators", on("sound", json!({ "from": format!("track:{first}") })));
    mms.get("modulators", on("band", json!({ "band": "low" })));
    mms.get("modulators", on("set", json!({ "setting": "Release", "to": 80 })));
    let told = mms.get("get_device", json!({ "action": "modulators", "device": synth }))["modulators"].as_array().unwrap().iter().find(|m| m["index"] == modulator).unwrap()["follows"].clone();
    assert_eq!((&told["sound"], &told["set"]["High Cut"], &told["set"]["Release"]), (&json!(format!("track:{first}")), &json!("150 Hz"), &json!("80 ms")));

    let kick = json!({ "action": "click_sample", "device": synth, "path": "/nothing.wav" });
    assert!(mms.call("device_content", kick).unwrap_err().contains("is no Kick Synth but Polysynth"));
}

#[test]
fn a_track_takes_the_sound_of_a_device_deep_in_another() {
    let mut mms = Quiet::new();
    let [drums, voice] = [0, 1].map(|i| mms.app.project.tracks[i].id.0);
    let device = |mms: &mut Quiet, more: Value| {
        let mut args = json!({ "action": "add", "track": drums });
        args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        mms.get("devices", args)["device"].clone()
    };
    let machine = device(&mut mms, json!({ "name": "Drum Machine" }));
    let reverb = device(&mut mms, json!({ "name": "Reverb", "output_of": machine, "output": 1 }));
    // Found in the tree by its name, taken by its key.
    let sources = mms.get("get_library", json!({ "action": "audio_sources", "track": voice }))["sources"].clone();
    let within = |of: &Value, name: &str| of.as_array().unwrap().iter().find(|o| o["name"] == name).unwrap_or_else(|| panic!("{name} in {of}")).clone();
    assert_eq!(sources.as_array().unwrap().len(), 1, "not itself");
    let kick = within(&within(&sources[0]["within"], "Drum Machine")["within"], "Kick");
    let key = within(&kick["within"], "Reverb")["key"].clone();
    assert_eq!((&key, &kick["key"]), (&json!(format!("device:{reverb}")), &json!(format!("output:{machine}:1"))));
    let input = |track: u64, input: &Value| json!({ "action": "set", "track": track, "input": input });
    mms.step("tracks", input(voice, &key), "Track Input");
    assert_eq!(mms.get("get_state", json!({}))["tracks"][1]["input"], key);
    assert!(mms.call("tracks", input(drums, &json!(format!("track:{voice}")))).unwrap_err().contains("round in a loop"));
    assert!(mms.call("tracks", input(voice, &json!("device:4000"))).is_err());
    // And a device listens to one.
    let ducker = mms.get("devices", json!({ "action": "add", "track": voice, "name": "Ducker" }))["device"].clone();
    for (args, is) in [(json!({ "source": kick["key"] }), kick["key"].clone()), (json!({}), Value::Null)] {
        let mut args = args;
        args.as_object_mut().unwrap().extend(json!({ "action": "key_input", "device": ducker }).as_object().unwrap().clone());
        mms.get("devices", args);
        assert_eq!(mms.get("get_state", json!({}))["tracks"][1]["devices"][0]["key_input"], is);
    }
}

#[test]
fn a_device_is_keyed_from_the_layer_beside_it() {
    let mut mms = Quiet::new();
    let track = mms.app.project.tracks[0].id.0;
    let add = |mms: &mut Quiet, name: &str, on: Option<&Value>| {
        let mut args = json!({ "action": "add", "track": track, "name": name });
        if let Some(on) = on {
            args.as_object_mut().unwrap().extend(json!({ "output_of": on, "output": 1 }).as_object().unwrap().clone());
        }
        mms.get("devices", args)["device"].clone()
    };
    let layers = add(&mut mms, "Audio Layer", None);
    let ducker = add(&mut mms, "Ducker", Some(&layers));
    let sources = mms.get("get_library", json!({ "action": "audio_sources", "device": ducker }))["sources"].clone();
    let own = &sources[0];
    let layer = &own["within"][1];
    assert_eq!((&own["key"], &layer["name"], &layer["key"]), (&Value::Null, &json!("Audio Layer"), &Value::Null), "neither can be picked itself: {own}");
    assert_eq!(own["within"][0]["key"], json!(format!("before:{track}")));
    assert_eq!(layer["within"], json!([{ "name": "Layer 2", "key": format!("output:{layers}:2") }]));
    let key = |source: &Value| json!({ "action": "key_input", "device": ducker, "source": source });
    mms.step("devices", key(&layer["within"][0]["key"]), "Sidechain");
    for wrong in [format!("track:{track}"), format!("device:{layers}"), format!("output:{layers}:1")] {
        assert!(mms.call("devices", key(&json!(wrong))).unwrap_err().contains("loop"));
    }
    assert_eq!(mms.get("get_state", json!({}))["tracks"][0]["devices"][1]["key_input"], layer["within"][0]["key"]);
}

#[test]
fn a_clips_loop_is_turned_on_in_whole_steps_and_set_as_given() {
    let mut mms = Quiet::new();
    let project = &mut mms.app.project;
    let clip = project.new_clip(crate::model::ClipKind::Audio, 0.0, 1.0054);
    let id = clip.id.0;
    project.tracks[0].clips.push(clip);
    mms.app.step("Clip");
    for (given, is) in [(json!({ "on": true }), json!([0.0, 1.0])), (json!({ "range": [0.0, 1.0054] }), json!([0.0, 1.0054])), (json!({}), Value::Null)] {
        let mut args = json!({ "action": "loop", "clip": id });
        args.as_object_mut().unwrap().extend(given.as_object().unwrap().clone());
        if is.is_null() {
            mms.get("clips", json!({ "action": "loop", "clip": id, "range": [0.0, 0.5] }));
        }
        mms.step("clips", args.clone(), "Clip Loop");
        mms.get("clips", args);
        assert_eq!(mms.get("get_clips", json!({ "action": "list" }))["clips"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap()["loop"], is, "{given}");
    }
}

#[test]
fn an_agent_draws_a_duckers_curve_and_it_is_undone_as_the_users() {
    let mut mms = Quiet::new();
    let track = mms.app.project.tracks[0].id.0;
    let ducker = mms.get("devices", json!({ "action": "add", "track": track, "name": "Ducker" }))["device"].clone();
    let curve = |mms: &mut Quiet| mms.get("get_device", json!({ "action": "cycle", "device": ducker }));
    let first = curve(&mut mms);
    assert_eq!((&first["length"], first["points"].as_array().map(Vec::len)), (&json!(1.0), Some(2)));
    mms.step("device_content", json!({ "action": "add_cycle_point", "device": ducker, "beat": 0.25, "value": 0.4 }), "Edit Ducker Curve");
    mms.step("device_content", json!({ "action": "set_cycle_point", "device": ducker, "point": 1, "beat": 0.5, "shape": "hold" }), "Edit Ducker Curve");
    assert_eq!(curve(&mut mms)["points"][1], json!({ "beat": 0.5, "value": 0.4, "shape": "hold" }));
    assert!(mms.call("device_content", json!({ "action": "cycle_length", "device": ducker, "length": "1/4" })).unwrap_err().contains("Length"));
    mms.step("device_content", json!({ "action": "remove_cycle_point", "device": ducker, "point": 1 }), "Edit Ducker Curve");
    assert_eq!(curve(&mut mms), first);
}

#[test]
fn an_agent_draws_each_of_a_shapers_shapes_apart() {
    let mut mms = Quiet::new();
    let track = mms.app.project.tracks[0].id.0;
    let shaper = mms.get("devices", json!({ "action": "add", "track": track, "name": "Shaper" }))["device"].clone();
    let shape = |mms: &mut Quiet, part: &str| mms.get("get_device", json!({ "action": "cycle", "device": shaper }))[part].clone();
    let (pan, volume) = (shape(&mut mms, "pan"), shape(&mut mms, "volume"));
    mms.step("device_content", json!({ "action": "cycle_length", "device": shaper, "part": "pan", "length": "1/4" }), "Shape Length");
    mms.step("device_content", json!({ "action": "add_cycle_point", "device": shaper, "part": "pan", "beat": 0.9, "value": 0.25 }), "Edit Shape");
    assert_ne!(shape(&mut mms, "pan"), pan);
    assert_eq!(shape(&mut mms, "volume"), volume);
    assert!(mms.call("device_content", json!({ "action": "remove_cycle_point", "device": shaper, "point": 0 })).unwrap_err().contains("part"));
}

#[test]
fn notes_are_expressed_and_layers_set() {
    let mut mms = Quiet::new();
    let track = mms.app.project.tracks[0].id.0;
    let clip = mms.get("clips", json!({ "action": "add", "track": track, "kind": "midi", "start": 0, "length": 4 }))["clip"].as_u64().unwrap();
    let note = mms.get("notes", json!({ "action": "add", "clip": clip, "notes": [{ "pitch": 60, "start": 0, "length": 1 }] }))["note_ids"][0].clone();
    mms.step("notes", json!({ "action": "express", "clip": clip, "note": note, "expression": "slide", "curve": [{ "at": 0, "value": 0 }, { "at": 1, "value": 2, "shape": "sine" }] }), "Edit Pitch");
    let note = mms.get("get_clips", json!({ "action": "notes", "clip": clip }))["notes"][0].clone();
    assert_eq!((&note["pitch"], &note["name"]), (&json!(60), &json!("C3")));
    assert_eq!(note["expression"]["slide"], json!([{ "at": 0.0, "value": 0.0 }, { "at": 1.0, "value": 2.0, "shape": "sine" }]));

    mms.get("note_layers", json!({ "action": "add", "clip": clip, "kind": "strum", "start": 0, "end": 4 }));
    mms.get("note_layers", json!({ "action": "set", "clip": clip, "layer": 0, "spread": 0.1, "direction": "down" }));
    let layer = mms.get("get_clips", json!({ "action": "layers", "clip": clip }))["layers"][0].clone();
    assert_eq!((&layer["kind"], &layer["settings"]["spread"], &layer["settings"]["direction"]), (&json!("strum"), &json!(0.1), &json!("down")));
    assert_eq!(mms.call("note_layers", json!({ "action": "set", "clip": clip, "layer": 0 })).unwrap_err(), "nothing to set was given");
    // Taken as wrong rather than as nearly right.
    assert!(mms.call("note_layers", json!({ "action": "set", "clip": clip, "layer": 0, "spread": 9 })).unwrap_err().contains("from 0 to 0.25 beats"));
}

#[test]
fn an_arpeggiators_steps_are_written() {
    let mut mms = Quiet::new();
    let track = mms.app.project.tracks[0].id.0;
    let device = mms.get("devices", json!({ "action": "add", "track": track, "name": "Arpeggiator" }))["device"].clone();
    for (action, given) in [("length", json!({ "length": 2 })), ("velocity", json!({ "step": 1, "velocity": 150 })), ("ratchet", json!({ "step": 1, "times": 3 })), ("semitones", json!({ "step": 1, "semitones": -12 })), ("step", json!({ "step": 0, "play": "rest" })), ("double", json!({}))] {
        let mut given = given;
        (given["action"], given["device"]) = (action.into(), device.clone());
        mms.get("step_pattern", given);
    }
    let told = mms.get("get_device", json!({ "action": "pattern", "device": device }));
    assert_eq!(told["length"], 4);
    assert_eq!(told["steps"][3], json!({ "play": "note", "velocity": 150, "ratchet": 3, "semitones": -12 }));
    assert_eq!(told["steps"][2]["play"], "rest");
}

/// Everything that is only told is there to be told, of a project with one of each device.
#[test]
fn all_that_is_told_can_be_asked_for() {
    let mut mms = Quiet::new();
    let track = mms.app.project.tracks[0].id.0;
    let clip = mms.get("clips", json!({ "action": "add", "track": track, "kind": "midi", "start": 0, "length": 4 }))["clip"].clone();
    let animation = mms.get("clips", json!({ "action": "add", "track": track, "kind": "animation", "start": 4, "length": 4 }))["clip"].clone();
    mms.get("paint", json!({ "action": "stroke", "clip": animation, "beat": 0, "color": "#ff0000ff", "size": 10, "points": [[0.1, 0.2], [0.5, 0.5]], "taper": 0.5 }));
    assert_eq!(mms.get("get_clips", json!({ "action": "frames", "clip": animation })), json!({ "frames": [{ "beat": 0.0, "strokes": 1 }] }));
    for action in ["notes", "played", "layers", "slices", "takes"] {
        mms.get("get_clips", json!({ "action": action, "clip": clip }));
    }
    mms.get("get_clips", json!({ "action": "markers", "clip": animation }));
    for (name, action) in [("Drum Machine", "kit"), ("Acid Synth", "pattern"), ("Arpeggiator", "pattern"), ("Script", "script"), ("Sampler", "zones"), ("Time", "cycle"), ("Ducker", "cycle"), ("Drum Machine", "outputs"), ("Polysynth", "presets"), ("Reverb", "modulators"), ("Color", "inputs"), ("Mask", "mask")] {
        let device = mms.get("devices", json!({ "action": "add", "track": track, "name": name }))["device"].clone();
        let told = mms.get("get_device", json!({ "action": action, "device": device }));
        assert!(told.as_object().is_some_and(|o| !o.is_empty()), "{name} {action}: {told}");
    }
    for action in ["sections", "history", "bank", "launcher", "scope"] {
        mms.get("get_song", json!({ "action": action }));
    }
    for action in LIBRARY_ACTIONS {
        mms.get("get_library", json!({ "action": action }));
    }
    assert_eq!(mms.get("get_library", json!({ "action": "devices" }))["instrument"][0], "Polysynth");
    assert_eq!(mms.get("screenshot", json!({ "region": [0, 0, 10, 10] })), "a picture");
}

#[test]
fn an_agent_looks_closer_at_the_lows_in_the_scope() {
    let mut mms = Quiet::new();
    mms.get("meters", json!({ "action": "scope", "length": "1/4", "band": "low", "level": 4, "from": 0.25, "to": 0.35 }));
    let told = mms.get("get_song", json!({ "action": "scope" }));
    assert_eq!((&told["length"], &told["band"], &told["level"], &told["from"], &told["to"]), (&json!("1/4"), &json!("low"), &json!(4.0), &json!(0.25), &json!(0.35)));
    // Each band has a level of its own, and a new length is all in sight.
    mms.get("meters", json!({ "action": "scope", "band": "full", "length": "1 bar" }));
    let told = mms.get("get_song", json!({ "action": "scope" }));
    assert_eq!((&told["level"], &told["from"], &told["to"]), (&json!(1.0), &json!(0.0), &json!(4.0)));
    for (from, to) in [(1.0, 1.0), (3.0, 5.0)] {
        assert!(mms.call("meters", json!({ "action": "scope", "from": from, "to": to })).is_err());
    }
}

#[test]
fn an_agent_leaves_a_device_out_of_the_scope() {
    let mut mms = Quiet::new();
    let track = mms.get("tracks", json!({ "action": "add", "name": "Kick" }))["track"].clone();
    let mut add = |name: &str| mms.get("devices", json!({ "action": "add", "track": track, "name": name }))["device"].clone();
    let (scope, other) = (add("Scope"), add("Chorus"));
    for on in [false, true] {
        mms.get("meters", json!({ "action": "scope", "device": scope, "on": on }));
        assert_eq!(mms.get("get_song", json!({ "action": "scope" }))["sounds"][0]["hidden"], json!(!on));
    }
    assert!(mms.call("meters", json!({ "action": "scope", "device": other, "on": false })).is_err());
}

#[test]
fn an_agent_writes_an_audio_script() {
    let mut mms = Quiet::new();
    let track = mms.get("tracks", json!({ "action": "add", "name": "Keys" }))["track"].clone();
    let device = mms.get("devices", json!({ "action": "add", "track": track, "name": "Audio Script" }))["device"].clone();
    let told = mms.get("get_library", json!({ "action": "script_language", "of": "Audio Script" }));
    assert!(told["definitions"].as_str().unwrap().contains("reverb") && !told["definitions"].as_str().unwrap().contains("function arp") && told["guide"].as_str().unwrap().contains("How late"));
    let written = "return mix { input, input:pitch { by = knob('By', { max = 12, default = 7, unit = Unit.Semitones }) }:gain(-9) }";
    mms.step("script", json!({ "action": "write", "device": device, "text": written }), "Edit Script");
    let told = mms.get("get_device", json!({ "action": "script", "device": device }));
    assert!(told["knobs"] == json!(["By"]) && told["milliseconds_late"].as_f64().unwrap() > 10.0, "{told}");
    let examples = mms.get("get_library", json!({ "action": "script_examples", "of": "Audio Script", "find": "shimmer" }))["examples"].clone();
    assert!(examples.as_array().unwrap().len() == 1 && examples[0]["script"].as_str().unwrap().contains("feedback"));
    assert!(mms.call("script", json!({ "action": "to_clip", "device": device, "start": 0, "end": 4 })).is_err());
}

#[test]
fn an_agent_gives_an_instrument_script_its_samples() {
    let mut mms = Quiet::new();
    let track = mms.get("tracks", json!({ "action": "add", "name": "Keys" }))["track"].clone();
    let device = mms.get("devices", json!({ "action": "add", "track": track, "name": "Instrument Script" }))["device"].clone();
    mms.step("script", json!({ "action": "write", "device": device, "text": "local v = sample('Vox')\nreturn instrument { voice = function(note) return v:play { pitch = note.pitch } end }" }), "Edit Script");
    let path = std::env::temp_dir().join(format!("mms-tool-{} E2.wav", std::process::id()));
    crate::audio_data::write_wav(&path, 48000, &[0.1; 480], &[0.1; 480]).unwrap();
    assert!(mms.call("script", json!({ "action": "sample", "device": device, "slot": "Voice", "path": path })).unwrap_err().contains("only: Vox"));
    mms.step("script", json!({ "action": "sample", "device": device, "slot": "Vox", "path": path }), "Load Sample");
    let told = mms.get("get_device", json!({ "action": "script", "device": device }));
    assert_eq!(told["samples"], json!([{ "slot": "Vox", "file": path }]));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn an_agent_edits_the_notes_sung_in_a_clip() {
    use crate::audio::{dsp::midi_hz, measure};
    let mut mms = Quiet::new();
    let track = mms.get("tracks", json!({ "action": "add", "name": "Voice" }))["track"].clone();
    let clip = mms.get("clips", json!({ "action": "add", "track": track, "kind": "audio", "start": 0, "length": 4 }))["clip"].clone();
    // Two notes, a little over A3 and under C#4.
    let voice = |pitch: f64| measure::vowel(&measure::sung(48000.0, 0.8, |_| midi_hz(pitch), 1.0, 40).0, 48000.0);
    let rest = vec![0.0; 9600];
    let side: Vec<f32> = [voice(57.3), rest.clone(), voice(60.8), rest].concat().iter().map(|v| *v as f32).collect();
    let path = std::env::temp_dir().join(format!("mms-tool-{}-sung.wav", std::process::id()));
    crate::audio_data::write_wav(&path, 48000, &side, &side).unwrap();
    let asked = |action: &str| json!({ "action": action, "clip": clip });
    let with = |action: &str, more: Value| {
        let mut given = asked(action);
        given.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        given
    };
    assert!(mms.call("get_clips", asked("sung")).unwrap_err().contains("no file"));
    mms.get("clips", with("set_file", json!({ "path": path })));
    let started = std::time::Instant::now();
    while mms.call("get_clips", asked("sung")).is_err_and(|e| e == super::ANALYSING) {
        assert!(started.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(5));
        mms.app.video.poll_audio();
    }
    // Its syllables too, which quantizing goes by when told to.
    while mms.call("get_clips", with("transients", json!({ "syllables": true }))).is_err_and(|e| e == super::ANALYSING) {
        assert!(started.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(5));
        mms.app.video.poll_audio();
    }
    assert_eq!(mms.get("get_clips", with("transients", json!({ "syllables": true })))["seconds"].as_array().map(Vec::len), Some(2));
    mms.step("clip_timing", with("quantize", json!({ "syllables": true })), "Quantize Audio");
    mms.get("edit", json!({ "action": "undo" }));
    let told = |mms: &mut Quiet| mms.get("get_clips", asked("sung"))["notes"].as_array().unwrap().clone();
    let of = |notes: &[Value], key: &str| notes.iter().map(|n| n[key].as_f64().unwrap()).collect::<Vec<_>>();
    let near = |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.03);
    let found = told(&mut mms);
    assert!(near(&of(&found, "sung"), &[57.3, 60.8]) && near(&of(&found, "pitch"), &[57.3, 60.8]), "{found:?}");
    let starts = of(&found, "start");

    mms.step("clip_pitch", with("set", json!({ "notes": [starts[1]], "pitch": 62, "vibrato": 0.5 })), "Edit Pitch");
    let set = told(&mut mms);
    assert!(near(&of(&set, "pitch"), &[57.3, 62.0]) && set[1]["vibrato"] == 0.5 && set[0].get("vibrato").is_none(), "{set:?}");
    mms.step("clip_pitch", with("correct", json!({ "nearest": "semitones", "amount": 0.5 })), "Correct Pitch");
    assert!(near(&of(&told(&mut mms), "pitch"), &[57.15, 62.0]));
    mms.step("clip_pitch", with("split", json!({ "second": 0.4 })), "Split Sung Note");
    let split = told(&mut mms);
    assert_eq!(split.len(), 3);
    mms.step("clip_pitch", with("join", json!({ "notes": of(&split[..2], "start") })), "Join Sung Notes");
    assert_eq!(told(&mut mms).len(), 2);
    mms.step("clip_pitch", with("reset", json!({ "notes": [starts[1]] })), "Reset Pitch");
    mms.step("clip_pitch", asked("reset"), "Reset Pitch");
    assert_eq!(told(&mut mms), found);
    assert!(mms.call("clip_pitch", with("set", json!({ "notes": [0.9], "shift": 1 }))).unwrap_err().contains("no such notes"));
    assert!(mms.call("clip_pitch", with("set", json!({ "notes": [0.4] }))).is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn an_agent_writes_a_script() {
    let mut mms = Quiet::new();
    let track = mms.get("tracks", json!({ "action": "add", "name": "Keys" }))["track"].clone();
    let device = mms.get("devices", json!({ "action": "add", "track": track, "name": "Script" }))["device"].clone();
    let wrong = mms.get("script", json!({ "action": "write", "device": device, "text": "return input:transpose(Note.C2)" }));
    assert_eq!((&wrong["problems"][0]["line"], &wrong["problems"][0]["at"]), (&json!(1), &json!("Note.C2")));
    assert!(wrong["plays_meanwhile"].as_str().is_some_and(|s| s.ends_with("return input\n")));
    let bass = "return pattern { step = Length.Eighth, velocity = knob('Hard', { default = 0.5 }), steps = { play(Note.C1), rest } }";
    mms.step("script", json!({ "action": "write", "device": device, "text": bass }), "Edit Script");
    let told = mms.get("get_device", json!({ "action": "script", "device": device }));
    assert_eq!(told, json!({ "script": bass, "knobs": ["Hard"] }));
    let plays = mms.get("get_device", json!({ "action": "notes", "device": device, "start": 0, "end": 4 }));
    assert!(plays["count"].as_u64().unwrap() > 0 && plays["notes"][0]["start"] == 0.0, "{plays}");
    let examples = mms.get("get_library", json!({ "action": "script_examples", "find": "hook" }))["examples"].clone();
    assert!(examples.as_array().unwrap().len() == 1 && examples[0]["script"].as_str().unwrap().contains("pattern"));
    let clip = mms.get("script", json!({ "action": "to_clip", "device": device, "start": 0, "end": 4 }))["clip"].clone();
    assert_eq!(mms.get("get_clips", json!({ "action": "notes", "clip": clip }))["notes"].as_array().map(Vec::len), Some(4));
    assert!(mms.call("script", json!({ "action": "to_clip", "device": device, "start": 0 })).is_err());
}

#[test]
fn an_agent_sets_up_a_sampler() {
    let mut mms = Quiet::new();
    let track = mms.get("tracks", json!({ "action": "add", "name": "Keys" }))["track"].clone();
    let device = mms.get("devices", json!({ "action": "add", "track": track, "name": "Sampler" }))["device"].clone();
    let missing = mms.call("sampler", json!({ "action": "add", "device": device, "paths": ["/not/there.wav"], "key": "C1" }));
    assert_eq!(missing, Err("there is no /not/there.wav".into()));
    let id = Uid(device.as_u64().unwrap());
    let sampler = |mms: &mut Quiet, act: &mut dyn FnMut(&mut crate::model::sampler::Sampler)| act(mms.app.project.tracks.iter_mut().flat_map(|t| &mut t.devices).find(|d| d.id == id).and_then(|d| d.sampler.as_mut()).unwrap());
    let mut zone = 0;
    sampler(&mut mms, &mut |s| zone = s.add([crate::model::sampler::Zone::default()])[0]);
    let copy = mms.get("sampler", json!({ "action": "duplicate_zones", "device": device, "zones": [zone] }))["zones"][0].clone();
    mms.get("sampler", json!({ "action": "set_zone", "device": device, "zone": copy, "keys": [48, 64], "loop": "forward", "end": 1.5, "tracking": 50 }));
    mms.get("sampler", json!({ "action": "remove_zones", "device": device, "zones": [zone] }));
    mms.get("sampler", json!({ "action": "cut", "device": device, "cuts": "hand", "at": [0.5, 1.25] }));
    mms.step("sampler", json!({ "action": "loop_gain", "device": device, "gain": 18 }), "Edit Slices");
    assert!(mms.call("sampler", json!({ "action": "set_zone", "device": device, "zone": copy, "gain": 60 })).is_err(), "past what a sample is turned up by");
    mms.get("sampler", json!({ "action": "plays", "device": device, "plays": "slices" }));
    let told = mms.get("get_device", json!({ "action": "zones", "device": device }));
    assert_eq!(told["plays"], "slices");
    assert_eq!(told["zones"], json!([{ "zone": copy, "name": "No sample", "root": 60, "root_is": "C3", "keys": [48, 64], "loop": "forward", "end": 1.5, "tracking": 50.0 }]));
    // What has an end is given back the file's own.
    mms.step("sampler", json!({ "action": "set_zone", "device": device, "zone": copy, "end": 0 }), "Edit Zone");
    assert_eq!(mms.get("get_device", json!({ "action": "zones", "device": device }))["zones"][0]["end"], Value::Null);
    assert!(mms.call("sampler", json!({ "action": "remove_zones", "device": device, "zones": [zone] })).unwrap_err().contains("no zone"));
    sampler(&mut mms, &mut |s| assert_eq!((&s.slicing.hand[..], s.slicing.gain), (&[0.5, 1.25][..], 18.0)));
}

const LIBRARY_ACTIONS: [&str; 11] = ["devices", "script_language", "plugins", "missing_plugins", "files", "projects", "audio_sources", "midi_inputs", "settings", "themes", "layouts"];

#[test]
fn an_agent_reaches_the_app_over_http() {
    let mut mms = Quiet::new();
    mms.app.serve_agents(&mms.ctx);
    let (address, _) = found(&mms.app.session.agents.clone(), |_| true);
    let agent = std::thread::spawn({
        let address: Address = address.clone();
        move || {
            let listed = ask(&address, "tools/list", json!({}), &[]).json();
            let tempo = call(&address, "song", json!({ "action": "tempo", "bpm": 98 }));
            let wrong = call(&address, "song", json!({ "action": "tempo", "bpm": 9 }));
            let clicked = call(&address, "input", json!({ "action": "click", "x": 5, "y": 5 }));
            (listed, tempo, wrong, clicked)
        }
    });
    while !agent.is_finished() {
        mms.app.serve_agents(&mms.ctx);
        // As the frames do that take what was clicked and typed.
        mms.app.input_queue.pop_front();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let (listed, tempo, wrong, clicked) = agent.join().unwrap();
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), TOOLS.len());
    assert_eq!(tempo["structuredContent"], json!({ "done": true }));
    assert_eq!(mms.app.project.tempo, 98.0);
    assert_eq!((&wrong["isError"], &wrong["content"][0]["text"]), (&json!(true), &json!("song tempo: `bpm` is from 20 to 400 beats per minute, not 9")));
    assert_eq!(clicked["structuredContent"], json!({ "done": true }));
    assert!(crate::config::settings().agents.port.is_some(), "it is kept for the next start");
}

#[test]
fn notes_are_written_changed_and_deleted() {
    let mut mms = Quiet::new();
    let track = mms.app.project.tracks[0].id.0;
    let clip = mms.get("clips", json!({ "action": "add", "track": track, "kind": "midi", "start": 4, "length": 4 }))["clip"].clone();
    let notes = json!([{ "pitch": 60, "start": 0, "length": 1, "velocity": 0.5 }, { "pitch": 64, "start": 1.1, "length": 0.5, "pan": -1 }, { "pitch": 67, "start": 2, "length": 0.5 }]);
    let ids = mms.step("notes", json!({ "action": "add", "clip": clip, "notes": notes }), "Add 3 Notes")["note_ids"].clone();
    let told = |mms: &mut Quiet| mms.get("get_clips", json!({ "action": "notes", "clip": clip }))["notes"].clone();
    assert_eq!(told(&mut mms)[1], json!({ "id": ids[1], "pitch": 64, "name": "E3", "start": 1.1, "length": 0.5, "velocity": 0.8, "pan": -1.0 }));

    mms.step("notes", json!({ "action": "set", "clip": clip, "changes": [{ "note": ids[0], "pitch": 62, "velocity": 1 }] }), "Move Note");
    let first = told(&mut mms)[0].clone();
    assert_eq!((&first["pitch"], &first["velocity"], &first["start"], &first["length"]), (&json!(62), &json!(1.0), &json!(0.0), &json!(1.0)), "the rest stays");
    // Only those it is to, and with none given all.
    mms.get("note_layers", json!({ "action": "write", "kind": "quantize", "clip": clip, "grid": 0.5, "note_ids": [ids[0], ids[2]] }));
    assert_eq!(told(&mut mms)[1]["start"], 1.1);
    mms.step("note_layers", json!({ "action": "write", "kind": "quantize", "clip": clip, "grid": 0.5 }), "Quantize Notes");
    assert_eq!(told(&mut mms)[1]["start"], 1.0);

    mms.step("notes", json!({ "action": "stretch", "clip": clip, "factor": 2, "note_ids": [ids[1], ids[2]] }), "Stretch Notes");
    let laid: Vec<_> = told(&mut mms).as_array().unwrap().iter().map(|n| (n["start"].as_f64().unwrap(), n["length"].as_f64().unwrap())).collect();
    assert_eq!(laid, [(0.0, 1.0), (1.0, 1.0), (3.0, 1.0)]);
    assert!(mms.call("notes", json!({ "action": "stretch", "clip": clip, "factor": 0 })).is_err());

    mms.step("notes", json!({ "action": "remove", "clip": clip, "note_ids": [ids[0], ids[2]] }), "Delete 2 Notes");
    assert_eq!(told(&mut mms).as_array().unwrap().len(), 1);
    // One that is gone is no reason to do the rest.
    let gone = mms.call("notes", json!({ "action": "set", "clip": clip, "changes": [{ "note": ids[1], "pitch": 1 }, { "note": ids[0], "pitch": 1 }] }));
    assert!(gone.unwrap_err().contains("no note") && told(&mut mms)[0]["pitch"] == 64);
}

#[test]
fn a_track_and_its_clips_are_named_and_set() {
    let mut mms = Quiet::new();
    let state = mms.get("get_state", json!({}));
    let [track, other, master] = [&state["tracks"][0]["id"], &state["tracks"][1]["id"], &state["master"]["id"]].map(Value::clone);
    let set = |what: &str, value: Value| {
        let mut given = json!({ "action": "set", "track": track });
        given[what] = value;
        given
    };
    for (what, value, step) in [("name", json!("Choir"), "Rename Track"), ("volume", json!(-6), "Volume"), ("pan", json!(-50), "Pan"), ("mute", json!(true), "Mute"), ("solo", json!(true), "Solo"), ("armed", json!(true), "Arm")] {
        mms.step("tracks", set(what, value), step);
    }
    let told = mms.get("get_state", json!({}))["tracks"][0].clone();
    assert_eq!((&told["name"], &told["volume"], &told["mute"], &told["solo"], &told["armed"]), (&json!("Choir"), &json!("-6.0 dB"), &json!(true), &json!(true), &json!(true)));
    mms.step("tracks", json!({ "action": "set", "track": master, "volume": -3 }), "Volume");
    assert!(mms.call("tracks", json!({ "action": "set", "track": master, "mute": true })).unwrap_err().contains("only a volume and a pan"));
    assert_eq!(mms.call("tracks", json!({ "action": "set", "track": track })).unwrap_err(), "nothing to set was given");

    let clip = mms.step("clips", json!({ "action": "add", "track": track, "kind": "midi", "start": 0, "length": 4 }), "Add Clip")["clip"].clone();
    for (given, step) in [(json!({ "name": "Verse" }), "Rename Clip"), (json!({ "start": 8 }), "Move Clip"), (json!({ "length": 2 }), "Resize Clip"), (json!({ "muted": true }), "Mute Clip"), (json!({ "track": other }), "Move Clip")] {
        let mut given = given;
        (given["action"], given["clip"]) = (json!("set"), clip.clone());
        mms.step("clips", given, step);
    }
    let told = mms.get("get_clips", json!({ "action": "list", "track": other }))["clips"][0].clone();
    assert_eq!((&told["name"], &told["start"], &told["length"], &told["muted"]), (&json!("Verse"), &json!(8.0), &json!(2.0), &json!(true)));
    mms.step("clips", json!({ "action": "remove", "clips": [clip] }), "Delete Clip");
    assert!(mms.call("clips", json!({ "action": "remove", "clips": [clip] })).unwrap_err().contains("no clip"));
}

#[test]
fn a_masks_path_and_a_picture_input_are_set() {
    let mut mms = Quiet::new();
    let [track, other] = [0, 1].map(|i| mms.app.project.tracks[i].id.0);
    let mask = mms.get("devices", json!({ "action": "add", "track": track, "name": "Mask" }))["device"].clone();
    let path = |mms: &mut Quiet| mms.get("get_device", json!({ "action": "mask", "device": mask }))["points"].clone();
    let before = path(&mut mms).as_array().unwrap().len();
    let added = mms.step("device_content", json!({ "action": "add_mask_point", "device": mask, "number": 1, "x": 10, "y": -20 }), "Add Mask Point")["number"].clone();
    assert_eq!((added.as_u64(), path(&mut mms)[1].clone()), (Some(2), json!({ "number": 2, "x": 10.0, "y": -20.0, "curve": 0.0 })));
    mms.step("device_content", json!({ "action": "move_mask_point", "device": mask, "number": 2, "x": 15, "y": 5, "curve": 40 }), "Move Mask Point");
    assert_eq!(path(&mut mms)[1], json!({ "number": 2, "x": 15.0, "y": 5.0, "curve": 40.0 }));
    mms.step("device_content", json!({ "action": "remove_mask_point", "device": mask, "number": 2 }), "Remove Mask Point");
    assert_eq!(path(&mut mms).as_array().unwrap().len(), before);
    assert!(mms.call("device_content", json!({ "action": "remove_mask_point", "device": mask, "number": 16 })).unwrap_err().contains("points"));
    mms.get("device_content", json!({ "action": "show_handles", "device": mask, "on": true }));
    assert_eq!(mms.app.session.placing.map(|id| id.0), mask.as_u64());

    let displace = mms.get("devices", json!({ "action": "add", "track": track, "name": "Displace" }))["device"].clone();
    let input = mms.get("get_device", json!({ "action": "inputs", "device": displace }))["inputs"][0]["name"].clone();
    mms.get("devices", json!({ "action": "picture_input", "device": displace, "input": input, "from_track": other }));
    assert_eq!(mms.get("get_device", json!({ "action": "inputs", "device": displace }))["inputs"][0]["from_track"], other);

    let synth = mms.get("devices", json!({ "action": "add", "track": other, "name": "FM Synth" }))["device"].clone();
    mms.step("device_content", json!({ "action": "fm_algorithm", "device": synth, "algorithm": 8 }), "Algorithm 8");
}

#[test]
fn each_thing_an_agent_does_is_a_step_of_its_own() {
    let mut mms = Quiet::new();
    mms.app.serve_agents(&mms.ctx);
    let (address, _) = found(&mms.app.session.agents.clone(), |_| true);
    let agents: Vec<_> = ["One", "Two"]
        .map(|name| {
            let address: Address = address.clone();
            std::thread::spawn(move || call(&address, "tracks", json!({ "action": "add_return", "name": name })))
        })
        .into();
    // Both are there before anything is done.
    while mms.app.asked.len() < 2 {
        let calls = mms.app.server.as_ref().unwrap().calls();
        mms.app.asked.extend(calls);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    mms.end_frame();
    let steps = mms.app.history.entries().len();
    for done in 1..=2 {
        mms.app.serve_agents(&mms.ctx);
        mms.end_frame();
        assert_eq!(mms.app.history.entries().len(), steps + done);
    }
    agents.into_iter().for_each(|agent| assert!(agent.join().unwrap()["structuredContent"]["track"].is_u64()));
}

#[test]
fn a_report_tells_what_is_selected_and_not_who_sends_it() {
    let mut mms = Quiet::new();
    let track = mms.app.project.tracks[0].id.0;
    let clip = mms.get("clips", json!({ "action": "add", "track": track, "kind": "midi", "start": 0, "length": 4 }))["clip"].clone();
    mms.get("notes", json!({ "action": "add", "clip": clip, "notes": [{ "pitch": 61, "start": 0, "length": 1 }] }));
    mms.get("devices", json!({ "action": "add", "track": track, "name": "Polysynth" }));
    mms.get("tracks", json!({ "action": "select", "track": track }));
    mms.get("clips", json!({ "action": "open", "clip": clip }));
    let ctx = mms.ctx.clone();
    let state = mms.app.report_state(&ctx);
    let of = |asked: &str| state.iter().find(|(title, _)| title.contains(asked)).map(|(_, text)| text.as_str()).unwrap_or_else(|| panic!("{asked} is told"));
    assert!(of("get_state").contains("\"Polysynth\"") && of("\"notes\"").contains("C#3") && of("\"params\"").contains("Cutoff"));
    let settings = of("\"settings\"");
    assert!(settings.contains("\"audio_input\"") && !settings.contains("\"name\":") && !settings.contains("\"relay\""), "{settings}");
}

#[test]
fn agents_find_files_by_how_they_sound() {
    use crate::nebula::{Kind, tests::{folder, write}};
    let dir = folder("agents");
    for (name, kind) in [("a.wav", Kind::Kick), ("b.wav", Kind::Kick), ("c.wav", Kind::Hat), ("d.wav", Kind::Note)] {
        write(&dir.join(name), kind, name.len() as u32 + name.as_bytes()[0] as u32);
    }
    let mut mms = Quiet::new();
    mms.app.nebula.nebula.look(std::slice::from_ref(&dir));
    let began = std::time::Instant::now();
    while mms.app.nebula.nebula.cloud().stars.len() < 4 {
        assert!(began.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // As if the settings had this folder, which other tests share.
    let cloud = mms.app.nebula.nebula.cloud();
    let kicks = super::look::sounds_in(&cloud, Some(Kind::Kick), "");
    assert_eq!(kicks.iter().map(|k| k["path"].as_str().unwrap().to_string()).collect::<Vec<_>>(), [dir.join("a.wav"), dir.join("b.wav")].map(|p| p.display().to_string()));
    let alike = super::look::similar_in(&cloud, &dir.join("a.wav"), 2).unwrap();
    assert_eq!(alike[0]["path"], json!(dir.join("b.wav")));
    assert!(alike.len() == 2 && alike[0]["off"].as_f64() < alike[1]["off"].as_f64());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A folder of a test's own that presets are kept in, gone when it is done.
struct PresetHome(std::path::PathBuf);

impl PresetHome {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mms-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::presets::HOME.set(Some(dir.clone()));
        Self(dir)
    }
}

impl Drop for PresetHome {
    fn drop(&mut self) {
        crate::presets::HOME.set(None);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Puts a plugin of the tests' own on the first track.
fn with_plugin(mms: &mut Quiet, format: crate::model::PluginFormat, id: &str) -> (Uid, crate::plugin::fake::Fake) {
    let uid = mms.app.project.new_id();
    let (device, fake) = crate::plugin::fake::load(mms.app.audio.plugins.here(), uid, format, id);
    mms.app.project.tracks[0].devices.push(device);
    mms.end_frame();
    (uid, fake)
}

fn cutoff(mms: &Quiet) -> f32 {
    mms.app.project.tracks[0].devices.last().unwrap().params[0].value
}

#[test]
fn a_plugins_state_is_kept_as_a_preset_and_loading_it_is_a_step_that_goes_back_and_forth() {
    use crate::model::PluginFormat;
    let home = PresetHome::new("plugin-presets");
    let mut mms = Quiet::new();
    let (id, fake) = with_plugin(&mut mms, PluginFormat::Clap, "com.example.fake");
    let device = id.0;
    let names = |mms: &mut Quiet, device: u64| -> Vec<String> {
        let told = mms.get("get_device", json!({ "action": "presets", "device": device }));
        told["presets"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect()
    };
    let own = ["Warm Pad", "Glass Bell", "Sub Bass"];
    assert_eq!(names(&mut mms, device), own);

    // Kept with what only its state tells.
    *fake.sound.lock().unwrap() = crate::plugin::fake::Sound { cutoff: 0.25, patch: "growl".into() };
    let path = mms.get("presets", json!({ "action": "save", "device": device, "name": "Growl" }))["path"].as_str().unwrap().to_string();
    assert_eq!(std::path::Path::new(&path), home.0.join("presets/plugins/clap/com-example-fake/growl.mmsd"));
    *fake.sound.lock().unwrap() = crate::plugin::fake::Sound { cutoff: 0.75, patch: "bell".into() };
    mms.app.project.tracks[0].devices.last_mut().unwrap().params[0].value = 0.75;
    mms.end_frame();

    let sound = || fake.sound.lock().unwrap().clone();
    let gives = mms.step("presets", json!({ "action": "load", "device": device, "name": "growl" }), "Load Preset Growl");
    assert_eq!(gives["done"], true);
    assert_eq!((sound().patch.as_str(), cutoff(&mms)), ("growl", 0.25));
    mms.get("edit", json!({ "action": "undo" }));
    assert_eq!((sound(), cutoff(&mms)), (crate::plugin::fake::Sound { cutoff: 0.75, patch: "bell".into() }, 0.75), "back in the state it was in");
    mms.get("edit", json!({ "action": "redo" }));
    assert_eq!((sound().patch.as_str(), cutoff(&mms)), ("growl", 0.25));

    // What the plugin says of its parameters while it settles is part of the step.
    mms.get("edit", json!({ "action": "undo" }));
    let steps = mms.app.history.entries().len();
    mms.get("presets", json!({ "action": "load", "device": device, "name": "Growl" }));
    fake.sound.lock().unwrap().cutoff = 0.4;
    fake.says.lock().unwrap().push(PluginEvent::Value { id: 7, plain: 0.4 });
    assert!(mms.app.preset_settles().is_some());
    mms.app.sync_plugins(&mms.ctx.clone());
    mms.end_frame();
    assert_eq!((cutoff(&mms), mms.app.history.entries().len()), (0.4, steps + 1));
    mms.get("edit", json!({ "action": "undo" }));
    assert_eq!((sound().patch.as_str(), cutoff(&mms)), ("bell", 0.75));

    // One that fails leaves all as it was.
    let broken = crate::presets::Preset { state: Some(Arc::from(b"nonsense".as_slice())), ..crate::presets::find(&crate::presets::Owner::Plugin(PluginFormat::Clap, "com.example.fake".into()), "Growl").unwrap() };
    let (before, steps) = (mms.app.project.clone(), mms.app.history.entries().len());
    assert!(mms.app.load_preset(id, &broken).is_err());
    mms.end_frame();
    assert_eq!((sound().patch.as_str(), mms.app.project == before, mms.app.history.entries().len()), ("bell", true, steps));

    // Another plugin, or the same in another format, hasn't got it.
    let (other, _) = with_plugin(&mut mms, PluginFormat::Vst3, "com.example.fake");
    assert_eq!(names(&mut mms, other.0), own);
    assert_eq!(names(&mut mms, device), ["Growl", "Warm Pad", "Glass Bell", "Sub Bass"], "yours come first");
    mms.get("presets", json!({ "action": "delete", "device": device, "name": "Growl" }));
    assert!(!std::path::Path::new(&path).exists());
}

#[test]
fn a_saved_project_goes_back_over_a_preset_that_was_loaded() {
    let _home = PresetHome::new("plugin-presets-saved");
    let mut mms = Quiet::new();
    let (id, fake) = with_plugin(&mut mms, crate::model::PluginFormat::Clap, "com.example.saved");
    mms.get("presets", json!({ "action": "save", "device": id.0, "name": "Start" }));
    *fake.sound.lock().unwrap() = crate::plugin::fake::Sound { cutoff: 0.5, patch: "bell".into() };
    mms.end_frame();
    mms.get("presets", json!({ "action": "load", "device": id.0, "name": "Start" }));
    mms.end_frame();
    let project = mms.app.audio.plugins.with_states(&mms.app.project);
    let bytes = crate::file::to_bytes(&project, &mms.app.session.selection, Some(&mms.app.history)).unwrap();
    let loaded = crate::file::from_bytes(&bytes).unwrap();
    mms.app.project = loaded.project.clone();
    mms.app.history = History::restore(loaded.history.unwrap(), &loaded.project, &loaded.selection);
    assert_eq!(fake.sound.lock().unwrap().patch, "init");
    mms.get("edit", json!({ "action": "undo" }));
    assert_eq!(fake.sound.lock().unwrap().patch, "bell");
}

/// An OFX plugin's parameters are in the project, and the rest of it is a state its presets have too.
#[test]
fn a_video_plugins_preset_has_its_parameters_and_its_state() {
    use crate::model::{Extra, PluginFormat};
    let _home = PresetHome::new("ofx-presets");
    let mut mms = Quiet::new();
    let (id, _) = with_plugin(&mut mms, PluginFormat::Ofx, "net.example.blur");
    mms.app.audio.plugins = crate::plugin::Plugins::new(Arc::new(|| {}));
    let set = |mms: &mut Quiet, value: f32, text: &str, state: &[u8]| {
        let d = mms.app.project.tracks[0].devices.last_mut().unwrap();
        d.params[0].value = value;
        d.extras = vec![Extra { name: "title".into(), text: text.into(), ..Default::default() }];
        d.plugin.as_mut().unwrap().state = Some(state.into());
        mms.end_frame();
    };
    let is = |mms: &Quiet| {
        let d = mms.app.project.tracks[0].devices.last().unwrap();
        (d.params[0].value, d.extras[0].text.clone(), d.plugin.as_ref().unwrap().state.as_deref().unwrap().to_vec())
    };
    set(&mut mms, 0.2, "soft", b"one");
    mms.get("presets", json!({ "action": "save", "device": id.0, "name": "Soft" }));
    set(&mut mms, 0.9, "hard", b"two");
    mms.get("presets", json!({ "action": "load", "device": id.0, "name": "Soft" }));
    assert_eq!(is(&mms), (0.2, "soft".into(), b"one".to_vec()));
    mms.get("edit", json!({ "action": "undo" }));
    assert_eq!(is(&mms), (0.9, "hard".into(), b"two".to_vec()));
    mms.get("edit", json!({ "action": "redo" }));
    assert_eq!(is(&mms), (0.2, "soft".into(), b"one".to_vec()));
}

/// Goes on in all of `apps`, as they do each frame, until `ready`.
fn until(what: &str, apps: &mut [Quiet; 2], ready: impl Fn(&[Quiet; 2]) -> bool) {
    let start = std::time::Instant::now();
    while !ready(apps) {
        assert!(start.elapsed() < std::time::Duration::from_secs(20), "waited for {what}");
        for mms in apps.iter_mut() {
            mms.end_frame();
            mms.app.sync_multiplayer(&mms.ctx.clone());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// What a preset puts a plugin into reaches the others in a project, who haven't got its file.
#[test]
fn others_in_the_project_get_the_state_a_preset_puts_a_plugin_into() {
    let home = PresetHome::new("plugin-presets-shared");
    let mut mms = Quiet::new();
    let (id, mine) = with_plugin(&mut mms, crate::model::PluginFormat::Clap, "com.example.shared");
    *mine.sound.lock().unwrap() = crate::plugin::fake::Sound { cutoff: 0.25, patch: "growl".into() };
    let path = mms.app.save_preset(id, "Growl").unwrap();
    *mine.sound.lock().unwrap() = crate::plugin::fake::Sound { cutoff: 0.5, patch: "bell".into() };
    mms.end_frame();

    mms.app.host_over(crate::multiplayer::Route::Local("127.0.0.1:0".parse().unwrap()), "open", false).unwrap();
    let mut guest = Quiet::new();
    guest.app.joining = Some(mms.app.multiplayer.as_ref().unwrap().joined_by("Ben", "open"));
    let mut apps = [mms, guest];
    until("the project", &mut apps, |[_, guest]| guest.app.multiplayer.is_some());
    let (_, theirs) = crate::plugin::fake::load(apps[1].app.audio.plugins.here(), id, crate::model::PluginFormat::Clap, "com.example.shared");

    let preset = crate::presets::find(&crate::presets::Owner::Plugin(crate::model::PluginFormat::Clap, "com.example.shared".into()), "Growl").unwrap();
    apps[0].app.load_preset(id, &preset).unwrap();
    std::fs::remove_file(path).unwrap();
    let patch = |fake: &crate::plugin::fake::Fake| fake.sound.lock().unwrap().patch.clone();
    until("the preset", &mut apps, |[_, guest]| patch(&theirs) == "growl" && cutoff(guest) == 0.25);
    apps[0].get("edit", json!({ "action": "undo" }));
    until("what it was before", &mut apps, |[_, guest]| patch(&theirs) == "bell" && cutoff(guest) == 0.5);
    apps[0].get("edit", json!({ "action": "redo" }));
    until("the preset again", &mut apps, |[_, guest]| patch(&theirs) == "growl" && cutoff(guest) == 0.25);
    assert_eq!(patch(&mine), "growl");
    drop(home);
}

/// The presets a plugin offers are loaded as yours are, and one goes through all of them.
#[test]
fn the_presets_a_plugin_offers_are_loaded_as_steps() {
    let _home = PresetHome::new("plugin-presets-offered");
    let mut mms = Quiet::new();
    let (id, fake) = with_plugin(&mut mms, crate::model::PluginFormat::Au, "com.example.offers");
    let device = id.0;
    let patch = || fake.sound.lock().unwrap().patch.clone();
    mms.step("presets", json!({ "action": "load", "device": device, "name": "glass bell" }), "Load Preset Glass Bell");
    assert_eq!((patch().as_str(), cutoff(&mms)), ("Glass Bell", 0.2));
    let told = mms.get("get_device", json!({ "action": "presets", "device": device, "find": "bell" }));
    assert_eq!((&told["on"], &told["presets"], &told["changed_since"]), (&json!("Glass Bell"), &json!([{ "name": "Glass Bell" }]), &Value::Null));
    // One call right after another is a step each.
    for (action, name) in [("next", "Sub Bass"), ("next", "Warm Pad"), ("previous", "Sub Bass")] {
        assert_eq!(mms.get("presets", json!({ "action": action, "device": device }))["name"], name);
        assert_eq!(patch(), name);
    }
    mms.get("edit", json!({ "action": "undo" }));
    assert_eq!(patch(), "Warm Pad");
    mms.get("edit", json!({ "action": "undo" }));
    mms.get("edit", json!({ "action": "undo" }));
    assert_eq!((patch().as_str(), cutoff(&mms)), ("Glass Bell", 0.2));
    // Yours of that name takes the place of its own.
    *fake.sound.lock().unwrap() = crate::plugin::fake::Sound { cutoff: 0.9, patch: "mine".into() };
    mms.get("presets", json!({ "action": "save", "device": device, "name": "Warm Pad" }));
    mms.get("presets", json!({ "action": "next", "device": device }));
    assert_eq!(patch(), "Glass Bell");
    mms.get("presets", json!({ "action": "previous", "device": device }));
    assert_eq!(patch(), "mine");
}

/// What a plugin is on is said by what goes on in its own window too, but a knob turned there leaves
/// it on the preset it was set from.
#[test]
fn a_preset_picked_in_a_plugins_window_is_the_one_shown() {
    use crate::plugin::offered::Origin;
    let _home = PresetHome::new("plugin-presets-window");
    let mut mms = Quiet::new();
    let (id, fake) = with_plugin(&mut mms, crate::model::PluginFormat::Au, "com.example.window");
    let on = |mms: &Quiet| mms.app.project.tracks.iter().flat_map(|t| &t.devices).find(|d| d.id == id).unwrap().preset.clone();
    let say = |mms: &mut Quiet, event: PluginEvent| {
        mms.app.audio.plugins.here().stand_still(id);
        fake.says.lock().unwrap().push(event);
        mms.app.sync_plugins(&mms.ctx.clone());
        mms.end_frame();
    };
    mms.get("presets", json!({ "action": "load", "device": id.0, "name": "Glass Bell" }));
    // Said while mms loads one, it is what mms loads.
    fake.says.lock().unwrap().push(PluginEvent::Preset(Some(Origin::Factory(0))));
    mms.app.sync_plugins(&mms.ctx.clone());
    assert_eq!(on(&mms).as_deref(), Some("Glass Bell"));
    say(&mut mms, PluginEvent::Value { id: 7, plain: 0.7 });
    assert_eq!((on(&mms).as_deref(), cutoff(&mms)), (Some("Glass Bell"), 0.7));
    say(&mut mms, PluginEvent::Preset(Some(Origin::Factory(2))));
    assert_eq!(on(&mms).as_deref(), Some("Sub Bass"));
    say(&mut mms, PluginEvent::Preset(Some(Origin::Factory(99))));
    assert_eq!(on(&mms).as_deref(), Some("Sub Bass"), "one it doesn't offer says nothing");
    mms.get("edit", json!({ "action": "undo" }));
    assert_eq!(on(&mms).as_deref(), Some("Glass Bell"));
    say(&mut mms, PluginEvent::Preset(None));
    assert_eq!(on(&mms), None);
}
