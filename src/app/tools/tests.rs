//! The tools as a whole, and used by an agent on an app that has no window.

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui;
use serde_json::{Value, json};

use super::*;
use crate::mcp::server::{Address, listed};
use crate::mcp::tests::{ask, call, found};
use crate::mcp::tool::readme;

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
        match self.app.call_tool(&self.ctx, tool, given, "tester")? {
            Reply::Now(answer) => Ok(answer.value),
            Reply::Look(_) => Ok(json!("a picture")),
            Reply::Input(batches) => Ok(json!(batches.len())),
        }
    }

    fn get(&mut self, tool: &str, given: Value) -> Value {
        self.call(tool, given.clone()).unwrap_or_else(|e| panic!("{tool} {given}: {e}"))
    }
}

/// The parameters named in a command's words.
fn named(words: &str) -> Vec<(&str, bool)> {
    words
        .split_whitespace()
        .filter_map(|w| {
            let (before, rest) = w.split_once('{')?;
            let name = rest.strip_suffix('}').expect("a parameter ends its word");
            let bare = before.is_empty() && !name.contains('=');
            Some((name.split('=').next().unwrap_or_default().trim_start_matches(['#', '~']), bare))
        })
        .collect()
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
            if let Run::Says(words, _) = action.run {
                let named = named(words);
                let mut left_out = None;
                for (name, bare) in &named {
                    let param = action.takes.iter().find(|p| p.name == *name).unwrap_or_else(|| panic!("{called} doesn't take {name}"));
                    // What comes after a word that isn't there would be taken for it.
                    if *bare {
                        assert!(left_out.is_none() || !param.needed, "{called}: {name} comes after {left_out:?}, which may be left out");
                        left_out = left_out.or((!param.needed).then_some(*name));
                    }
                }
                let about_target = |name: &str| words.contains("{target}") && [TARGET_RETURN.name, TARGET_DEVICE.name, PARAM.name].contains(&name);
                for param in action.takes {
                    assert!(named.iter().any(|(name, _)| *name == param.name) || about_target(param.name), "{called} takes {} for nothing", param.name);
                }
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

/// What is left to move over from the socket: `cargo test commands_without_a_tool -- --ignored --nocapture`.
#[test]
#[ignore = "it only lists"]
fn commands_without_a_tool() {
    let source = include_str!("../commands.rs");
    let commands = source.lines().filter_map(|l| l.strip_prefix("            \"")?.split_once(" => ").map(|(names, _)| format!("\"{names}")));
    let sources = [include_str!("arrange.rs"), include_str!("files.rs"), include_str!("look.rs"), include_str!("notes.rs"), include_str!("play.rs"), include_str!("sound.rs"), include_str!("window.rs")].concat();
    for names in commands {
        for name in names.split('|').map(|n| n.trim().split(' ').next().unwrap_or_default().trim_matches('"')) {
            if ![format!("\"{name} "), format!("\"{name}\"")].iter().any(|n| sources.contains(n)) {
                println!("{name}");
            }
        }
    }
    println!("{} actions still go through the socket's words", TOOLS.iter().flat_map(|t| t.actions).filter(|a| matches!(a.run, Run::Says(..))).count());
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
    let input = |track: u64, input: &Value| json!({ "action": "input", "track": track, "input": input });
    assert!(mms.get("tracks", input(voice, &key))["input"].as_str().unwrap().contains("\"Drum Machine\" Kick Reverb"));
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
fn notes_are_expressed_and_layers_set() {
    let mut mms = Quiet::new();
    let track = mms.app.project.tracks[0].id.0;
    let clip = mms.get("clips", json!({ "action": "add", "track": track, "kind": "midi", "start": 0, "length": 4 }))["clip"].as_u64().unwrap();
    if let Ok(midi) = mms.app.midi_mut(Uid(clip)) {
        midi.notes.push(crate::model::Note { id: 1, pitch: 60, start: 0.0, length: 1.0, velocity: 0.8, pan: 0.0, slide: Vec::new(), pressure: Vec::new(), timbre: Vec::new() });
    }
    mms.get("notes", json!({ "action": "express", "clip": clip, "note": 1, "expression": "slide", "curve": [{ "at": 0, "value": 0 }, { "at": 1, "value": 2, "shape": "sine" }] }));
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
    for (name, action) in [("Drum Machine", "kit"), ("Acid Synth", "pattern"), ("Arpeggiator", "pattern"), ("Sampler", "zones"), ("Time", "cycle"), ("Drum Machine", "outputs"), ("Polysynth", "presets"), ("Reverb", "modulators"), ("Color", "inputs")] {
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
fn an_agent_sets_up_a_sampler() {
    let mut mms = Quiet::new();
    let track = mms.get("tracks", json!({ "action": "add", "name": "Keys" }))["track"].clone();
    let device = mms.get("devices", json!({ "action": "add", "track": track, "name": "Sampler" }))["device"].clone();
    let missing = mms.call("sampler", json!({ "action": "add", "device": device, "paths": ["/not/there.wav"], "key": "C1" }));
    assert_eq!(missing, Err("/not/there.wav not found".into()));
    let id = Uid(device.as_u64().unwrap());
    let sampler = |mms: &mut Quiet, act: &mut dyn FnMut(&mut crate::model::sampler::Sampler)| act(mms.app.project.tracks.iter_mut().flat_map(|t| &mut t.devices).find(|d| d.id == id).and_then(|d| d.sampler.as_mut()).unwrap());
    let mut zone = 0;
    sampler(&mut mms, &mut |s| zone = s.add([crate::model::sampler::Zone::default()])[0]);
    let copy = mms.get("sampler", json!({ "action": "duplicate_zones", "device": device, "zones": [zone] }))["zones"][0].clone();
    mms.get("sampler", json!({ "action": "set_zone", "device": device, "zone": copy, "settings": ["keys=C2,E3", "loop=forward"] }));
    mms.get("sampler", json!({ "action": "remove_zones", "device": device, "zones": [zone] }));
    mms.get("sampler", json!({ "action": "cut", "device": device, "cuts": "hand", "at": [0.5, 1.25] }));
    mms.get("sampler", json!({ "action": "plays", "device": device, "plays": "slices" }));
    let told = mms.get("get_device", json!({ "action": "zones", "device": device }))["sampler"].to_string();
    assert!(told.contains("plays slices") && told.contains(&format!("zone {copy} ")) && !told.contains(&format!("zone {zone} ")) && told.contains("keys=48,64 loop=forward"), "{told}");
    sampler(&mut mms, &mut |s| assert_eq!(s.slicing.hand, [0.5, 1.25]));
}

const LIBRARY_ACTIONS: [&str; 10] = ["devices", "plugins", "missing_plugins", "files", "projects", "audio_sources", "midi_inputs", "settings", "themes", "layouts"];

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
        if mms.app.input_queue.pop_front().is_none() {
            mms.app.input_done.drain(..).for_each(|done| done());
        }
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
