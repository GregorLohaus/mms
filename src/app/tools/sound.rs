//! Devices: what makes and changes the sound and the picture of a track, and what each has besides
//! its parameters.

use std::path::PathBuf;

use serde_json::json;

use super::arrange::{HANDLES, POINT_BEAT, POINT_VALUE, SHAPE, TENSION};
use super::{App, DEVICE, Did, ON, PARAM, PATH, Reply, Run, TARGET, TARGET_DEVICE, TARGET_RETURN, ANY_TRACK, changes, done, edit_point, loses, new_point, no_param, remove_point, something, told};
use crate::mcp::tool::{Args, Kind, Param, Tool};
use crate::model::shaper::Part;
use crate::model::drum_machine::{self, Kit, Source};
use crate::model::pattern::{Play, Row, note_name, parse_note};
use crate::model::sampler::{Cuts, LoopMode, MOST_SLICES, Play as ZonePlay, Sampler};
use crate::model::{Branch, ChainKind, Device, DeviceKind, MediaRef, ModSource, Modulator, ParamTarget, Pattern, Step, Track, Uid, follow, mask, poly};
use crate::session::Goes;
use crate::ui;
use crate::ui::device_list::Choice;

const PINNED: Param = Param::new("pinned", Kind::Flag, "It stays when the user clicks a panel, or not");
const COLLAPSED: Param = Param::new("collapsed", Kind::Flag, "It shows only its title bar, or all of it");
const NAME: Param = Param::new("name", Kind::Choice(|| DeviceKind::ALL.into_iter().flat_map(|k| Device::catalog(k)).copied().collect()), "Which of mms's own devices").needed();
const OUTPUT_OF: Param = Param::new("output_of", Kind::Id, "Puts it in the parallel chain on an output of this device, by its id, not in the track's");
const OUTPUT: Param = Param::new("output", Kind::count(1, 64), "With output_of: which output, from 1");
const PLUGIN: Param = Param::new("plugin", Kind::Text, "What the plugin is called (get_library plugins)").needed();
const FORMAT: Param = Param::new("format", Kind::Choice(|| vec!["clap", "vst3", "au", "ofx"]), "Which of several of that name");
const POSITION: Param = Param::new("position", Kind::count(1, 1000), "Its place in the chain, from 1; without it, the last it fits");
const VALUE: Param = Param::new("value", Kind::within(0.0, 1.0), "The value, from the parameter's lowest (0) to its highest (1); get_device says what each means").needed();
const WHAT: Param = Param::new("what", Kind::Choice(|| vec!["device", "modulators"]), "The device, or only its modulators").needed();
const WHICH_OUTPUT: Param = Param { needed: true, about: "Which output, from 1", ..OUTPUT };
const DEVICES_: Param = Param::new("devices", Kind::List(&Kind::Id), "The ids of devices of one track").needed();
const AFTER: Param = Param::new("after", Kind::Id, "The device they go after, by its id; without it, the last places they fit");
const KEY_SOURCE: Param = Param::new("source", Kind::Text, "What it listens to, by its key (get_library audio_sources with `device`)");
const PICTURE_OF: Param = Param::new("from_track", Kind::Id, "The track whose picture it is, by its id");
const INPUT: Param = Param::new("input", Kind::Text, "What the input is called (get_device inputs)").needed();

pub static DEVICES: Tool<Run> = Tool {
    name: "devices",
    title: "Devices",
    about: "Adds, moves and sets the devices of tracks: instruments, effects and plugins. get_state lists them, get_device tells of one.",
    open: false,
    actions: &[
        changes("add", "adds one of mms's own devices; gives its id", &[ANY_TRACK, NAME, OUTPUT_OF, OUTPUT], add),
        changes("add_plugin", "adds a plugin; gives its id", &[ANY_TRACK, PLUGIN, FORMAT], |app, _, args| {
            let at = app.any_track(args)?.id;
            let info = plugin(app, at, args)?;
            takes(app.any_track(args)?, info.kind())?;
            app.session.selection.track = Some(at);
            bring(app, Choice::Plugin(info), Goes::To(at, None))
        }),
        changes("set_param", "sets a parameter; gives what it is then", &[DEVICE, PARAM.needed(), VALUE], |app, _, args| {
            let param = args.need("param")?;
            let device = app.device_mut(args)?;
            if param >= device.params.len() {
                return Err(no_param(device, param));
            }
            let param = &mut device.params[param];
            param.value = args.need("value")?;
            Ok(json!({ "is": param.format(param.value) }).into())
        }),
        changes("enable", "turns a device on or off", &[DEVICE, ON.needed()], |app, _, args| {
            app.device_mut(args)?.enabled = args.on("on");
            done()
        }),
        changes("remove", "takes a device away", &[DEVICE], |app, _, args| {
            let (at, id) = app.device_place(args)?;
            app.project.track_mut(at).ok_or("no such track")?.remove_device(id);
            app.session.selection.prune(&app.project);
            done()
        }),
        changes("replace", "puts another of mms's own devices of the same kind in the place of a device, whose sidechain and parallel chains it takes over where it can; gives its id", &[DEVICE, NAME], |app, _, args| {
            let (name, kind) = (args.need::<String>("name")?, app.device_at(args)?.1.kind);
            let own = Device::catalog(kind).iter().find(|n| **n == name).ok_or_else(|| format!("{name} is no {} device: only another of its kind takes a device's place", kind.label()))?;
            replace(app, args, Choice::Own(own))
        }),
        changes("replace_with_plugin", "puts a plugin of the same kind there; gives its id", &[DEVICE, PLUGIN, FORMAT], |app, _, args| {
            let at = app.device_place(args)?.0;
            let info = plugin(app, at, args)?;
            replace(app, args, Choice::Plugin(info))
        }),
        changes("move", "moves a device to another place in its track's chain, or into the parallel chain on an output", &[DEVICE, OUTPUT_OF, OUTPUT, POSITION], move_device),
        changes("key_input", "has a device that listens to another sound (a sidechain) listen to that one; without it, to none", &[DEVICE, KEY_SOURCE], |app, _, args| {
            let (_, device) = app.device_at(args)?;
            if !device.takes_key() && !device.draws_sound() {
                return Err(format!("{} listens to no other sound", device.name));
            }
            let (id, key) = (device.id, heard(app, args, KEY_SOURCE)?);
            app.project.set_key(id, key)?;
            app.did("Sidechain")
        }),
        changes("picture_input", "gives an effect the picture of another track as an input: an OFX one, a Mask or a Displace whose Source is Track; without it, none", &[DEVICE, INPUT, PICTURE_OF], |app, _, args| {
            let source = args.get("from_track").map(|id| app.track_index(id)).transpose()?.map(|i| app.project.tracks[i].id);
            let name: String = args.need("input")?;
            let input = app.device_mut(args)?.inputs.iter_mut().find(|i| i.clip == name).ok_or_else(|| format!("no input {name} (get_device inputs lists them)"))?;
            input.source = source;
            done()
        }),
        changes("select", "picks devices in the device panel and no others", &[DEVICES_], |app, _, args| {
            pick(app, args)?;
            done()
        }),
        changes("copy", "copies devices with all that is in them; gives their names", &[DEVICES_], |app, _, args| {
            let track = pick(app, args)?;
            copy(app, track)
        }),
        changes("cut", "copies devices and takes them away", &[DEVICES_], |app, _, args| {
            let track = pick(app, args)?;
            let answer = copy(app, track)?;
            let gone = ui::devices::remove_picked(&mut app.project, &mut app.session, track);
            app.step(ui::devices::counted("Cut", gone));
            Ok(answer)
        }),
        changes("paste", "adds the copied devices to a track; gives the new ones' ids", &[ANY_TRACK, AFTER], |app, _, args| {
            let track = app.any_track(args)?.id;
            let after = args.get("after").map(|id| app.find_device(id)).transpose()?;
            if after.is_some_and(|(on, _)| on.id != track) {
                return Err("the device they are to go after is on another track".into());
            }
            let after = after.map(|(_, d)| d.id);
            let made = ui::devices::paste(&mut app.project, &mut app.session, track, after)?;
            Ok(json!({ "devices": made }).into())
        }),
        changes("open_editor", "opens a device's editor, a plugin's too", &[DEVICE], |app, _, args| {
            let (track, device) = app.device_at(args)?;
            let (id, title, own) = (device.id, format!("{} — {}", device.name, track.name), has_editor(device));
            if own {
                app.session.open_editor(id, None);
            } else {
                app.audio.plugins.open_editor(id, &title)?;
            }
            done()
        }),
        changes("close_editor", "closes it", &[DEVICE], |app, _, args| {
            let (_, device) = app.device_at(args)?;
            let (id, own) = (device.id, has_editor(device));
            if own {
                app.session.close_editor(id, None);
            } else {
                app.audio.plugins.close_editor(id);
            }
            done()
        }),
        changes("editor_window", "pins the window of a device's editor, so that it stays when the user clicks a panel, or collapses it to its title bar, which stays too; a plugin's not on Linux or in a process of its own", &[DEVICE, PINNED, COLLAPSED], |app, _, args| {
            let (_, device) = app.device_at(args)?;
            if !has_editor(device) && !(device.plugin.is_some() && app.audio.plugins.editor_inside(device.id)) {
                return Err("its editor is no window of mms's".into());
            }
            let standing = app.session.standing.entry((device.id, None)).or_default();
            standing.pinned = args.get("pinned").unwrap_or(standing.pinned);
            standing.collapsed = args.get("collapsed").unwrap_or(standing.collapsed);
            done()
        }),
        changes("show_output", "shows the parallel chain on an output in the device panel, or folds it", &[DEVICE, WHICH_OUTPUT, ON.needed()], |app, _, args| {
            let (at, source) = app.device_place(args)?;
            let (track, output) = (app.project.track(at).ok_or("no such track")?, args.need::<usize>("output")? - 1);
            let index = track.devices.iter().position(|d| d.id == source).ok_or("no such device")?;
            if !track.listed_outputs(index).iter().any(|o| o.0 == output) {
                return Err("it has no such output (get_device outputs lists them)".into());
            }
            let branch = Branch { source, output };
            if args.on("on") {
                app.session.show_output(branch);
            } else {
                app.session.open_outputs.remove(&branch);
            }
            done()
        }),
        changes("fold", "folds a device in the device panel to its name, or hides its modulators", &[DEVICE, WHAT, ON.needed()], |app, _, args| {
            let what = args.need::<String>("what")?;
            let (track, id) = app.device_at(args).map(|(track, device)| (track.id, device.id))?;
            let device = app.project.track_mut(track).and_then(|t| t.devices.iter_mut().find(|d| d.id == id)).ok_or("no such device")?;
            let fold = if what == "device" { ui::modulators::fold_device } else { ui::modulators::fold };
            fold(device, args.on("on"), &mut app.session);
            done()
        }),
        changes("reload_plugin", "starts a plugin that has crashed again", &[DEVICE], |app, _, args| {
            let id = app.device_at(args)?.1.id;
            app.audio.plugins.reload(id);
            done()
        }),
        changes("restart_ofx", "starts an OFX effect's own process again", &[DEVICE], |app, _, args| {
            crate::ofx::restart(app.device_at(args)?.1.id);
            done()
        }),
        changes("own_process", "runs every instance of that plugin in a process of its own, or not", &[DEVICE, ON.needed()], |app, _, args| {
            let plugin = app.device_at(args)?.1.plugin.as_ref().ok_or("that is no plugin")?;
            crate::plugin::set_isolated(plugin, args.on("on"));
            done()
        }),
    ],
};

/// Whether its editor is one of mms's own.
fn has_editor(device: &Device) -> bool {
    device.plugin.is_none() && ui::synth_editor::has_editor(device)
}

/// The plugin asked for, to go on the track `on`.
fn plugin(app: &App, on: Uid, args: &Args) -> Result<crate::plugin::PluginInfo, String> {
    let name = args.need::<String>("plugin")?;
    let format = args.get::<String>("format").and_then(|f| crate::model::PluginFormat::from_key(&f));
    let found = app.session.plugin_list.iter().find(|p| p.name.eq_ignore_ascii_case(&name) && format.is_none_or(|f| f == p.format));
    let info = found.cloned().ok_or_else(|| format!("no plugin {name} (get_library plugins lists them)"))?;
    if info.format == crate::model::PluginFormat::Ofx && on == app.project.master.id {
        return Err("no OFX effect works on the master's picture".into());
    }
    Ok(info)
}

fn replace(app: &mut App, args: &Args, choice: Choice) -> Did {
    let old = app.device_place(args)?.1;
    bring(app, choice, Goes::InsteadOf(old))
}

/// Puts a device where it goes and gives its id, a plugin's once it is loaded.
fn bring(app: &mut App, choice: Choice, goes: Goes) -> Did {
    let id = ui::devices::bring(&mut app.project, &mut app.session, &mut app.audio.plugins, &choice, goes)?;
    Ok(if matches!(choice, Choice::Plugin(_)) { Reply::Landed(id) } else { json!({ "device": id.0 }).into() })
}

/// Says why a device of `kind` can't go in the chain of the track at `at`, if it can't.
fn takes(track: &Track, kind: DeviceKind) -> Result<(), String> {
    if track.chain_kind(None).takes(kind) { Ok(()) } else { Err("a return takes audio effects only".into()) }
}

/// The parallel chain an action is about, if it is about one, which has to be on the track `on`.
fn branch(app: &App, on: Uid, args: &Args) -> Result<Option<Branch>, String> {
    let (of, output) = match (args.get("output_of"), args.get::<usize>("output")) {
        (Some(of), Some(output)) => (of, output),
        (None, None) => return Ok(None),
        _ => return Err("`output_of` and `output` go together".into()),
    };
    let (track, source) = app.find_device(of)?;
    if track.id != on {
        return Err("a parallel chain is on the same track as the device whose output it takes".into());
    }
    match source.outputs().len() {
        0 => Err(format!("{} has one output", source.name)),
        count if output > count => Err(format!("{} has {count} outputs", source.name)),
        _ => Ok(Some(Branch { source: source.id, output: output - 1 })),
    }
}

/// Why a device can't go in a parallel chain of `chain`.
fn nested(chain: ChainKind) -> String {
    match chain {
        ChainKind::Instruments => "an instrument layer's chain takes instruments and audio effects, none with outputs of their own".into(),
        _ => "a parallel chain takes audio effects, none with outputs of their own".into(),
    }
}

fn add(app: &mut App, _: &eframe::egui::Context, args: &Args) -> Did {
    let (at, name) = (app.any_track(args)?.id, args.need::<String>("name")?);
    let id = app.project.new_id();
    let device = Device::create(&name, id).ok_or_else(|| format!("no device {name}"))?;
    match branch(app, at, args)? {
        Some(branch) => {
            let track = app.project.track_mut(at).ok_or("no such track")?;
            let (places, chain) = (track.chain(Some(branch)), track.chain_kind(Some(branch)));
            let kinds: Vec<_> = places.iter().map(|i| track.devices[*i].kind).collect();
            if device.output_capacity() > 0 || !crate::model::fits(&kinds, chain, places.len(), device.kind, None) {
                return Err(nested(chain));
            }
            track.insert_in_chain(device, Some(branch), places.len());
            app.session.show_output(branch);
        }
        None => {
            takes(app.any_track(args)?, device.kind)?;
            app.project.track_mut(at).ok_or("no such track")?.insert_device(device);
        }
    }
    Ok(json!({ "device": id.0 }).into())
}

fn move_device(app: &mut App, _: &eframe::egui::Context, args: &Args) -> Did {
    let (at, id) = app.device_place(args)?;
    let branch = branch(app, at, args)?;
    let track = app.project.track_mut(at).ok_or("no such track")?;
    let from = track.devices.iter().position(|d| d.id == id).ok_or("no such device")?;
    let (device, chain) = (&track.devices[from], track.chain_kind(branch));
    let kind = device.kind;
    if branch.is_some() && (device.output_capacity() > 0 || !chain.takes(kind)) {
        return Err(nested(chain));
    }
    let places = track.chain(branch);
    let kinds: Vec<_> = places.iter().map(|i| track.devices[*i].kind).collect();
    let own = places.iter().position(|i| *i == from);
    let fits = |to: &usize| crate::model::fits(&kinds, chain, *to, kind, own);
    let to = match args.get::<usize>("position") {
        Some(n) => (n - 1).min(places.len()),
        // At the end, or for the track's chain the last place its kind fits.
        None => (0..=places.len()).rev().find(fits).unwrap_or(places.len()),
    };
    if !fits(&to) {
        return Err("there it would break the chain's order: note effects, instruments, audio effects, video effects".into());
    }
    track.move_to_chain(from, branch, to);
    if let Some(branch) = branch {
        app.session.show_output(branch);
    }
    app.did("Move Device")
}

/// What an action has something listen to, if it says so.
fn heard(app: &App, args: &Args, param: Param) -> Result<Option<crate::model::AudioSource>, String> {
    args.get::<String>(param.name).map(|key| app.source(&key)).transpose()
}

/// Picks the devices given, and gives their track.
fn pick(app: &mut App, args: &Args) -> Result<Uid, String> {
    let ids: Vec<Uid> = args.need("devices")?;
    let track = app.find_device(ids[0])?.0.id;
    for id in &ids {
        if app.find_device(*id)?.0.id != track {
            return Err("the devices picked are all on one track".into());
        }
    }
    app.session.selection.devices = ids.into_iter().collect();
    app.session.selection.track = Some(track);
    Ok(track)
}

fn copy(app: &mut App, track: Uid) -> Did {
    let board = ui::devices::copy(&app.project, track, &app.session.selection, &mut app.audio.plugins).ok_or("no devices are picked")?;
    let answer = json!({ "copied": board.names() });
    app.session.device_clipboard = Some(board);
    Ok(answer.into())
}

const PRESET: Param = Param::new("name", Kind::Text, "The preset's name").needed();

pub static PRESETS: Tool<Run> = Tool {
    name: "presets",
    title: "Presets",
    about: "Loads and keeps presets of devices, plugins as well as mms's own. get_device presets lists them.",
    open: false,
    actions: &[
        changes("load", "sets a device to a preset; tells what of it couldn't be had here", &[DEVICE, PRESET], |app, _, args| {
            let (device, owner) = presets_of(app, args)?;
            let wanted: String = args.need("name")?;
            let preset = crate::presets::find(&owner, &wanted).ok_or_else(|| format!("it has no preset {wanted} (get_device presets lists them)"))?;
            let unknown = app.load_preset(device, &preset)?;
            Ok(told(json!({ "done": true, "not_on_this_device": unknown, "samples_not_found": preset.missing_samples() })).into())
        }),
        changes("next", "goes to the next preset; gives its name", &[DEVICE], |app, _, args| step_preset(app, args, 1)),
        changes("previous", "goes to the one before", &[DEVICE], |app, _, args| step_preset(app, args, -1)),
        loses("save", "keeps how a device is set as a preset of the user's, over one of that name; gives its file", &[DEVICE, PRESET], |app, _, args| {
            let (device, _) = presets_of(app, args)?;
            Ok(json!({ "path": app.save_preset(device, &args.need::<String>("name")?)? }).into())
        }),
        loses("delete", "deletes one of the user's presets", &[DEVICE, PRESET], |app, _, args| {
            crate::presets::delete(&presets_of(app, args)?.1, &args.need::<String>("name")?)?;
            done()
        }),
    ],
};

/// The device given, and what its presets are kept by.
pub(super) fn presets_of(app: &App, args: &Args) -> Result<(Uid, crate::presets::Owner), String> {
    let (_, device) = app.device_at(args)?;
    if !crate::presets::supported(device) {
        return Err("it has nothing to set".into());
    }
    Ok((device.id, crate::presets::Owner::of(device)))
}

fn step_preset(app: &mut App, args: &Args, by: i32) -> Did {
    let (id, _) = presets_of(app, args)?;
    let (_, device) = app.device_at(args)?;
    let preset = crate::presets::step(device, by).ok_or_else(|| format!("{} has no presets", device.name))?;
    app.load_preset(id, &preset)?;
    Ok(json!({ "name": preset.name }).into())
}

const MODULATOR: Param = Param::new("modulator", Kind::INDEX, "A modulator's index in the device (get_device modulators)").needed();
const MOD_LENGTH: Param = Param::new("length", Kind::Text, "How long its curve is: a note value (1/16, 1/4T), bars (2 bars) or a number of beats");
const SOURCE: Param = Param::new("source", Kind::Choice(|| ModSource::ALL.into_iter().map(|s| s.key()).collect()), "What drives it: its curve, how loud a sound is, or each note's pressure, timbre or pitch").needed();
const AMOUNT: Param = Param::new("amount", Kind::within(-1.0, 1.0), "How far it moves the parameter, of its whole range; 0.25 without it");
const POINT: Param = Param::new("point", Kind::INDEX, "A point's index in the curve").needed();
const FOLLOWED: Param = Param::new("from", Kind::Text, "The sound it follows, by its key (get_library audio_sources), on its own track or another");
const BAND: Param = Param::new("band", Kind::Choice(|| vec!["all", "low", "mid", "high"]), "Which part of the sound: all of it, under 150 Hz, 250 to 2500 Hz or over 5 kHz").needed();
const SETTING: Param = Param::new("setting", Kind::Choice(|| follow::SETTINGS.to_vec()), "What of how it follows the sound").needed();
const SET_TO: Param = Param::new("to", Kind::any(""), "What that is then: in Hz, dB or ms as it is; for Follow, 0 the level and 1 each hit").needed();

pub static MODULATORS: Tool<Run> = Tool {
    name: "modulators",
    title: "Modulators",
    about: "Gives a device modulators: curves that go round, or sounds followed, and move parameters of its track while it plays. get_device modulators tells them.",
    open: false,
    actions: &[
        changes("add", "adds one, a bar long without length; gives its index", &[DEVICE, MOD_LENGTH], |app, _, args| {
            let length = length(app, args)?.unwrap_or(app.project.beats_per_bar as f64);
            let added = app.device_mut(args)?.add_modulator(Modulator::new(length));
            app.step("Add Modulator");
            Ok(json!({ "modulator": added }).into())
        }),
        changes("remove", "takes one away", &[DEVICE, MODULATOR], |app, _, args| {
            modulator_mut(app, args)?;
            app.device_mut(args)?.modulators.remove(args.need("modulator")?);
            app.session.mapping = None;
            app.did("Remove Modulator")
        }),
        changes("length", "sets how long its curve is", &[DEVICE, MODULATOR, MOD_LENGTH.needed()], |app, _, args| {
            let length = length(app, args)?.ok_or("`length` is missing")?;
            modulator_mut(app, args)?.set_length(length);
            app.did("Modulator Length")
        }),
        changes("source", "sets what drives it", &[DEVICE, MODULATOR, SOURCE], |app, _, args| {
            modulator_mut(app, args)?.source = ModSource::from_key(&args.need::<String>("source")?).ok_or("no such source")?;
            app.did("Modulator Source")
        }),
        changes("sound", "has one whose source is audio follow that sound; without it, its own track's, or on a Visualizer what it draws", &[DEVICE, MODULATOR, FOLLOWED], |app, _, args| {
            let from = heard(app, args, FOLLOWED)?;
            modulator_mut(app, args)?.follow.from = from;
            app.did("Followed Sound")
        }),
        changes("band", "has it follow only a part of the sound", &[DEVICE, MODULATOR, BAND], |app, _, args| {
            let name: String = args.need("band")?;
            let band = follow::BANDS.iter().position(|b| b.0.eq_ignore_ascii_case(&name)).ok_or("no such band")?;
            modulator_mut(app, args)?.follow.set_band(band);
            app.did("Modulator Band")
        }),
        changes("set", "sets how it follows the sound", &[DEVICE, MODULATOR, SETTING, SET_TO], |app, _, args| {
            let name: String = args.need("setting")?;
            let param = modulator_mut(app, args)?.follow.params.iter_mut().find(|p| p.name == name).ok_or("no such setting")?;
            param.value = param.normalize(args.need("to")?);
            app.did(format!("Modulator {name}"))
        }),
        changes("map", "has it move a parameter", &[DEVICE, MODULATOR, TARGET, TARGET_RETURN, TARGET_DEVICE, PARAM, AMOUNT], |app, _, args| {
            let target = app.moving_target(args, app.device_at(args)?.0)?;
            modulator_mut(app, args)?.set_amount(target, args.get("amount").unwrap_or(crate::model::MAP_AMOUNT));
            app.did("Map Modulator")
        }),
        changes("unmap", "has it leave a parameter alone again", &[DEVICE, MODULATOR, TARGET, TARGET_RETURN, TARGET_DEVICE, PARAM], |app, _, args| {
            let target = app.target(args)?;
            modulator_mut(app, args)?.unmap(target);
            app.did("Unmap Modulator")
        }),
        changes("mapping", "has what the user turns next be mapped to it, or stops that", &[DEVICE, MODULATOR, ON.needed()], |app, _, args| {
            modulator_mut(app, args)?;
            let this = Some((app.device_at(args)?.1.id, args.need("modulator")?));
            app.session.mapping = this.filter(|_| args.on("on"));
            app.session.modulator = this;
            done()
        }),
        changes("add_point", "adds a point to its curve; gives its index", &[DEVICE, MODULATOR, POINT_BEAT.needed(), POINT_VALUE.needed()], |app, _, args| {
            let (modulator, mut point) = (modulator_mut(app, args)?, new_point(args)?);
            point.beat = point.beat.min(modulator.length);
            let at = crate::model::insert_point(&mut modulator.points, point);
            app.step("Edit Modulator");
            Ok(json!({ "point": at }).into())
        }),
        changes("set_point", "changes what is given of a point", &[DEVICE, MODULATOR, POINT, POINT_BEAT, POINT_VALUE, SHAPE, TENSION, HANDLES], |app, _, args| {
            let modulator = modulator_mut(app, args)?;
            let point = super::point_mut(&mut modulator.points, args)?;
            edit_point(point, args)?;
            point.beat = point.beat.min(modulator.length);
            crate::model::sort_points(&mut modulator.points);
            app.did("Edit Modulator")
        }),
        changes("remove_point", "takes a point away", &[DEVICE, MODULATOR, POINT], |app, _, args| {
            remove_point(&mut modulator_mut(app, args)?.points, args)?;
            app.did("Edit Modulator")
        }),
    ],
};

/// The length given in beats, if one is.
fn length(app: &App, args: &Args) -> Result<Option<f64>, String> {
    let read = |text: String| crate::model::parse_mod_length(&text, app.project.beats_per_bar).ok_or_else(|| format!("{text} is no length: 1/16, 1/4T, 2 bars or a number of beats"));
    args.get("length").map(read).transpose()
}

fn modulator_mut<'a>(app: &'a mut App, args: &Args) -> Result<&'a mut Modulator, String> {
    let at: usize = args.need("modulator")?;
    app.device_mut(args)?.modulators.get_mut(at).ok_or_else(|| format!("no modulator {at} (get_device modulators lists them)"))
}

const STEPS: Param = Param::new("length", Kind::count(1, Pattern::MAX as i64), "How many steps play").needed();
const STEP: Param = Param::new("step", Kind::count(0, Pattern::MAX as i64 - 1), "A step, from 0").needed();
const PLAY: Param = Param::new("play", Kind::Text, "A note (C1 or 36; an Arpeggiator's is note, as its keys say which), rest, or tie to hold the note before").needed();
const ACCENT: Param = Param::new("accent", Kind::Flag, "Louder and brighter");
const SLIDE: Param = Param::new("slide", Kind::Flag, "Glides into the next note");
const STEP_VELOCITY: Param = Param::new("velocity", Kind::count(1, Step::HARDEST as i64), "How hard, in percent of the key's").needed();
const RATCHET: Param = Param::new("times", Kind::count(1, Step::MOST_RATCHET as i64), "How often it is struck within the step").needed();
const SEMITONES: Param = Param::new("semitones", Kind::count(-Step::FURTHEST as i64, Step::FURTHEST as i64), "How far from the key").needed();
const SEED: Param = Param::new("seed", Kind::count(0, u32::MAX as i64), "The same number gives the same pattern");
const BY: Param = Param::new("by", Kind::count(-127, 127), "How far: steps to the right, or semitones up; less than 0 the other way").needed();

pub static PATTERN: Tool<Run> = Tool {
    name: "step_pattern",
    title: "Step patterns",
    about: "Writes the steps an Acid Synth plays, or those an Arpeggiator plays its keys by. get_device pattern tells them.",
    open: false,
    actions: &[
        changes("step", "sets what a step plays", &[DEVICE, STEP, PLAY, ACCENT, SLIDE], |app, _, args| {
            on_step(app, args, |step, arpeggio| {
                let what: String = args.need("play")?;
                match Play::from_key(&what) {
                    Some(play) if play != Play::Note || arpeggio => step.play = play,
                    _ if arpeggio => return Err("an Arpeggiator's step is note, rest or tie".into()),
                    _ => *step = Step { accent: args.on("accent"), slide: args.on("slide"), ..Step::note(key(&what)?) },
                }
                Ok(())
            })
        }),
        changes("accent", "accents an Acid Synth's step or not", &[DEVICE, STEP, ON.needed()], |app, _, args| {
            on_step(app, args, |step, _| {
                step.accent = args.on("on");
                Ok(())
            })
        }),
        changes("slide", "has an Acid Synth's step glide into the next or not", &[DEVICE, STEP, ON.needed()], |app, _, args| {
            on_step(app, args, |step, _| {
                step.slide = args.on("on");
                Ok(())
            })
        }),
        changes("velocity", "sets how hard an Arpeggiator's step is struck", &[DEVICE, STEP, STEP_VELOCITY], |app, _, args| {
            on_step(app, args, |step, _| {
                step.velocity = args.need("velocity")?;
                Ok(())
            })
        }),
        changes("ratchet", "has an Arpeggiator's step struck several times", &[DEVICE, STEP, RATCHET], |app, _, args| {
            on_step(app, args, |step, _| {
                step.ratchet = args.need("times")?;
                Ok(())
            })
        }),
        changes("semitones", "has an Arpeggiator's step play higher or lower than its key", &[DEVICE, STEP, SEMITONES], |app, _, args| {
            on_step(app, args, |step, _| {
                step.set_semitones(args.need("semitones")?);
                Ok(())
            })
        }),
        changes("length", "sets how many steps play", &[DEVICE, STEPS], |app, _, args| {
            on_pattern(app, args, |pattern, _| {
                pattern.set_length(args.need("length")?);
                Ok(())
            })
        }),
        changes("double", "makes it twice as long, repeating it", &[DEVICE], |app, _, args| {
            on_pattern(app, args, |pattern, _| {
                pattern.double();
                Ok(())
            })
        }),
        changes("shift", "moves the steps along, round the end", &[DEVICE, BY], |app, _, args| {
            on_pattern(app, args, |pattern, _| {
                pattern.shift(args.need("by")?);
                Ok(())
            })
        }),
        changes("transpose", "moves an Acid Synth's notes up or down", &[DEVICE, BY], |app, _, args| {
            on_pattern(app, args, |pattern, _| {
                pattern.transpose(args.need("by")?);
                Ok(())
            })
        }),
        changes("random", "makes a pattern up", &[DEVICE, SEED], |app, _, args| {
            on_pattern(app, args, |pattern, arpeggio| {
                let seed = args.get("seed").unwrap_or_else(crate::model::pattern::fresh_seed);
                if arpeggio { pattern.vary(seed) } else { pattern.randomize(seed) }
                Ok(())
            })
        }),
        changes("clear", "empties it, or has every step of an Arpeggiator play the same again", &[DEVICE], |app, _, args| {
            on_pattern(app, args, |pattern, arpeggio| {
                if arpeggio {
                    *pattern = Pattern { length: pattern.length, ..Pattern::even() };
                } else {
                    pattern.clear();
                }
                Ok(())
            })
        }),
    ],
};

const SCRIPT_TEXT: Param = Param::new("text", Kind::Text, "The whole script, in Luau").needed();
pub(super) const FROM_BEAT: Param = Param { needed: false, about: "Where to start; without it, at the time selected, the loop or the playhead", ..super::START };
pub(super) const TO_BEAT: Param = Param { needed: false, about: "Where to stop", ..super::END };

/// From where to where, if it was said.
pub(super) fn stretch(args: &Args) -> Result<Option<(f64, f64)>, String> {
    match (args.get("start"), args.get("end")) {
        (Some(start), Some(end)) => Ok(Some((start, end))),
        (None, None) => Ok(None),
        _ => Err("start and end go together".into()),
    }
}

pub static SCRIPT: Tool<Run> = Tool {
    name: "script",
    title: "Scripts",
    about: "Writes what a Script, an Audio Script or an Instrument Script does. A Script is a note effect or a generator of notes. An Audio Script is an effect on a sound. An Instrument Script says what a note sounds like. A script is typed Luau and returns its notes, sound or instrument: return input:transpose(Interval.Octave), or return input:lowpass { cutoff = 800 }. Read get_library script_language for the device first; get_library script_examples has whole ones to start from. After writing, get_device notes tells what a Script plays, and get_device script what is written. Its knobs are the device's parameters, and the samples an Instrument Script names are filled with the action sample.",
    open: false,
    actions: &[
        changes("write", "writes the whole script; tells what is wrong in it, where what was right before plays on, and its knobs", &[DEVICE, SCRIPT_TEXT], |app, ctx, args| {
            let (track, device) = app.device_at(args)?;
            let (track, device) = (track.id, device.id);
            let text: String = args.need("text")?;
            app.project.track_mut(track).and_then(|t| t.write_script(device, &text)).ok_or("this device has no script")?;
            app.step("Edit Script");
            super::look::script(app, ctx, args)
        }),
        changes("sample", "puts a sound file, or a video, whose picture the track shows as it plays, in a slot that an Instrument Script made with sample(…); the parameter named after it with Root is the key it was recorded at", &[DEVICE, SLOT, PATH], |app, _, args| {
            let (name, path) = (args.need::<String>("slot")?, file(args)?);
            let device = app.device_mut(args)?;
            let slots = device.script.as_ref().ok_or("this device has no script")?.slots();
            let slot = slots.iter().position(|s| *s == name).ok_or_else(|| format!("its script has no sample of that name, only: {}", slots.join(", ")))?;
            device.load_script_sample(slot, path);
            app.did("Load Sample")
        }),
        changes("to_clip", "writes the notes a note effect plays into a new clip on its track, over what is there, and turns it off with the note effects before it; gives the clip", &[DEVICE, FROM_BEAT, TO_BEAT], |app, _, args| {
            let device = app.device_at(args)?.1.id;
            Ok(json!({ "clip": app.write_notes(device, stretch(args)?)?.0 }).into())
        }),
    ],
};

const SLOT: Param = Param::new("slot", Kind::Text, "The sample's name in the script").needed();

/// Does something to the pattern of a device, which is told whether that is an Arpeggiator.
fn on_pattern(app: &mut App, args: &Args, act: impl FnOnce(&mut Pattern, bool) -> Result<(), String>) -> Did {
    let device = app.device_mut(args)?;
    let arpeggio = device.name == "Arpeggiator";
    act(device.pattern.as_mut().ok_or("this device plays no pattern")?, arpeggio)?;
    app.did("Edit Pattern")
}

fn on_step(app: &mut App, args: &Args, act: impl FnOnce(&mut Step, bool) -> Result<(), String>) -> Did {
    let step: usize = args.need("step")?;
    on_pattern(app, args, |pattern, arpeggio| act(&mut pattern.steps[step], arpeggio))
}

/// A key by its name or its number.
fn key(text: &str) -> Result<u8, String> {
    parse_note(text).ok_or_else(|| format!("{text} is no note: C1 or 36"))
}

const PAD: Param = Param::new("pad", Kind::count(1, drum_machine::PADS as i64), "A pad, from 1").needed();
const PAD_NAME: Param = Param::new("name", Kind::Text, "What the pad is called").needed();
const NOTE: Param = Param::new("note", Kind::Text, "A note: C1 or 36").needed();
const PAD_SOURCE: Param = Param::new("source", Kind::Choice(|| Source::ALL.into_iter().map(|s| s.key()).collect()), "What the pad plays").needed();
const CHOKE: Param = Param::new("choke", Kind::count(0, 4), "The group whose pads cut each other off; 0 is none").needed();
const PAD_PARAM: Param = Param::new("param", Kind::Text, "What the parameter of the pad's synth is called").needed();
const PAD_VALUE: Param = Param::new("value", Kind::any("the parameter's own unit"), "What it is set to").needed();
const PAD_PRESET: Param = Param::new("preset", Kind::Text, "A preset of the pad's synth").needed();
const KIT_PATTERN: Param = Param::new("pattern", Kind::count(1, drum_machine::PATTERNS as i64), "A pattern, from 1").needed();
const KIT_STEPS: Param = Param::new("length", Kind::count(1, drum_machine::MAX_STEPS as i64), "How many steps it has").needed();
const LINE: Param = Param::new("steps", Kind::Text, "A character for each step: . is off, o soft, x normal, X an accent").needed();
const KIT_STEP: Param = Param::new("step", Kind::count(1, drum_machine::MAX_STEPS as i64), "A step, from 1").needed();
const LEVEL: Param = Param::new("level", Kind::Choice(|| vec![".", "o", "x", "X"]), "Off, soft, normal or an accent").needed();

pub static KIT: Tool<Run> = Tool {
    name: "drum_kit",
    title: "Drum Machine's kit",
    about: "Sets up the pads of a Drum Machine and writes its patterns. get_device kit tells them.",
    open: false,
    actions: &[
        changes("pad_name", "names a pad", &[DEVICE, PAD, PAD_NAME], |app, _, args| {
            on_pad(app, args, |pad| {
                pad.name = args.need("name")?;
                Ok(())
            })
        }),
        changes("pad_note", "sets the note that plays a pad", &[DEVICE, PAD, NOTE], |app, _, args| {
            on_pad(app, args, |pad| {
                pad.note = key(&args.need::<String>("note")?)?;
                Ok(())
            })
        }),
        changes("pad_source", "sets what a pad plays: a synth or a sample", &[DEVICE, PAD, PAD_SOURCE], |app, _, args| {
            on_pad(app, args, |pad| {
                pad.source = Source::from_key(&args.need::<String>("source")?).ok_or("no such source")?;
                Ok(())
            })
        }),
        changes("pad_choke", "has a pad cut off the others of a group", &[DEVICE, PAD, CHOKE], |app, _, args| {
            on_pad(app, args, |pad| {
                pad.choke = args.need("choke")?;
                Ok(())
            })
        }),
        changes("pad_param", "sets a parameter of a pad's synth", &[DEVICE, PAD, PAD_PARAM, PAD_VALUE], |app, _, args| {
            on_pad(app, args, |pad| {
                let name: String = args.need("param")?;
                let mut params = pad.params(pad.source);
                let param = params.iter_mut().find(|p| p.name.eq_ignore_ascii_case(&name)).ok_or_else(|| format!("{} has no {name}", pad.source.label()))?;
                param.value = param.normalize(args.need("value")?);
                pad.set_params(pad.source, &params);
                Ok(())
            })
        }),
        changes("pad_preset", "has a pad's synth sound as a preset; tells what couldn't be found", &[DEVICE, PAD, PAD_PRESET], |app, _, args| {
            let (pad, wanted) = (pad(args)?, args.need::<String>("preset")?);
            let kit = kit_mut(app, args)?;
            let synth = drum_machine::source_device(kit.pads[pad].source).ok_or("a sample pad takes a sample, not a preset")?;
            let preset = crate::presets::find(&crate::presets::Owner::Device(synth.to_string(), DeviceKind::Instrument), &wanted).ok_or_else(|| format!("no {synth} preset {wanted}"))?;
            kit.pads[pad].take_preset(&preset);
            // A kick's click is the pad's sample.
            if kit.pads[pad].source == Source::Kick
                && let Some(sample) = app.device_mut(args)?.samples.get_mut(pad)
            {
                *sample = preset.first_sample();
            }
            app.step("Load Pad Sound");
            Ok(told(json!({ "done": true, "samples_not_found": preset.missing_samples() })).into())
        }),
        changes("pad_sample", "has a pad play a sound file, or a video, whose picture its track shows then", &[DEVICE, PAD, PATH], |app, _, args| {
            let (pad, sample) = (pad(args)?, media(file(args)?));
            kit_mut(app, args)?.pads[pad].source = Source::Sample;
            app.device_mut(args)?.samples[pad] = Some(sample);
            app.did("Load Sample")
        }),
        changes("open_pad", "opens the editor of a pad's synth", &[DEVICE, PAD], |app, _, args| {
            let pad = pad(args)?;
            drum_machine::source_device(kit_mut(app, args)?.pads[pad].source).ok_or("a sample pad has no synth editor")?;
            let id = app.device_at(args)?.1.id;
            app.session.open_editor(id, Some(pad));
            done()
        }),
        changes("close_pad", "closes it", &[DEVICE, PAD], |app, _, args| {
            let id = app.device_at(args)?.1.id;
            app.session.close_editor(id, Some(pad(args)?));
            done()
        }),
        changes("add_pattern", "adds an empty pattern; tells its number and note", &[DEVICE], |app, _, args| add_pattern(app, args, None)),
        changes("pattern_line", "writes all the steps of a pad in a pattern", &[DEVICE, KIT_PATTERN, PAD, LINE], |app, _, args| {
            on_kit_pattern(app, args, |pattern| {
                let pad = pad(args)?;
                pattern.steps[pad] = [0; drum_machine::MAX_STEPS];
                pattern.set_line(pad, &args.need::<String>("steps")?);
                Ok(())
            })
        }),
        changes("pattern_step", "sets one step", &[DEVICE, KIT_PATTERN, PAD, KIT_STEP, LEVEL], |app, _, args| {
            on_kit_pattern(app, args, |pattern| {
                pattern.steps[pad(args)?][args.need::<usize>("step")? - 1] = drum_machine::level_of(args.need("level")?);
                Ok(())
            })
        }),
        changes("pattern_length", "sets how many steps a pattern has", &[DEVICE, KIT_PATTERN, KIT_STEPS], |app, _, args| {
            on_kit_pattern(app, args, |pattern| {
                pattern.set_length(args.need("length")?);
                Ok(())
            })
        }),
        changes("pattern_note", "sets the note that plays a pattern", &[DEVICE, KIT_PATTERN, NOTE], |app, _, args| {
            on_kit_pattern(app, args, |pattern| {
                pattern.note = key(&args.need::<String>("note")?)?;
                Ok(())
            })
        }),
        changes("double_pattern", "makes a pattern twice as long, repeating it", &[DEVICE, KIT_PATTERN], |app, _, args| {
            on_kit_pattern(app, args, |pattern| {
                pattern.double();
                Ok(())
            })
        }),
        changes("duplicate_pattern", "copies a pattern; tells the copy's number and note", &[DEVICE, KIT_PATTERN], |app, _, args| {
            let from = kit_pattern(app, args)?;
            add_pattern(app, args, Some(from))
        }),
        changes("clear_pattern", "empties a pattern", &[DEVICE, KIT_PATTERN], |app, _, args| {
            on_kit_pattern(app, args, |pattern| {
                pattern.steps = [[0; drum_machine::MAX_STEPS]; drum_machine::PADS];
                Ok(())
            })
        }),
        changes("remove_pattern", "takes a pattern away", &[DEVICE, KIT_PATTERN], |app, _, args| {
            let (pattern, id) = (kit_pattern(app, args)?, app.device_at(args)?.1.id);
            kit_mut(app, args)?.patterns.remove(pattern);
            if app.session.pattern_play.is_some_and(|(d, p)| d == id && p >= pattern) {
                app.session.pattern_play = None;
            }
            app.did("Delete Pattern")
        }),
        changes("play_pattern", "plays a pattern until stop_pattern, in the open editor", &[DEVICE, KIT_PATTERN], |app, _, args| {
            // Playing it from the editor holds its note on the track, changing nothing of the kit.
            let (pattern, id) = (kit_pattern(app, args)?, app.device_at(args)?.1.id);
            app.session.open_editor(id, None);
            app.session.editor_focus = Some(id);
            app.session.pattern_play = Some((id, pattern));
            done()
        }),
        changes("stop_pattern", "stops the one that plays", &[], |app, _, _| {
            app.session.pattern_play = None;
            done()
        }),
    ],
};

fn kit_mut<'a>(app: &'a mut App, args: &Args) -> Result<&'a mut Kit, String> {
    app.device_mut(args)?.kit.as_mut().ok_or_else(|| "this device has no kit".into())
}

/// Which pad of a kit is given.
fn pad(args: &Args) -> Result<usize, String> {
    Ok(args.need::<usize>("pad")? - 1)
}

/// Which pattern of its kit is given.
fn kit_pattern(app: &mut App, args: &Args) -> Result<usize, String> {
    let (number, count) = (args.need::<usize>("pattern")?, kit_mut(app, args)?.patterns.len());
    if number <= count { Ok(number - 1) } else { Err(format!("the kit has {count} patterns")) }
}

fn on_pad(app: &mut App, args: &Args, act: impl FnOnce(&mut drum_machine::Pad) -> Result<(), String>) -> Did {
    act(&mut kit_mut(app, args)?.pads[pad(args)?])?;
    app.did("Edit Kit")
}

fn on_kit_pattern(app: &mut App, args: &Args, act: impl FnOnce(&mut drum_machine::DrumPattern) -> Result<(), String>) -> Did {
    let pattern = kit_pattern(app, args)?;
    act(&mut kit_mut(app, args)?.patterns[pattern])?;
    app.did("Edit Pattern")
}

fn add_pattern(app: &mut App, args: &Args, from: Option<usize>) -> Did {
    let kit = kit_mut(app, args)?;
    let at = kit.add_pattern(from).ok_or_else(|| format!("a kit has {} patterns at most", drum_machine::PATTERNS))?;
    let answer = json!({ "pattern": at + 1, "note": note_name(kit.patterns[at].note) });
    app.step(if from.is_some() { "Duplicate Pattern" } else { "New Pattern" });
    Ok(answer.into())
}

/// The file an action takes, which there is.
fn file(args: &Args) -> Result<PathBuf, String> {
    let path: PathBuf = args.need("path")?;
    if path.is_file() { Ok(path) } else { Err(format!("there is no file {}", path.display())) }
}

fn media(path: PathBuf) -> MediaRef {
    let mut media = MediaRef::default();
    media.set_path(path);
    media
}

const FILES: Param = Param::new("paths", Kind::List(&Kind::Text), "The whole paths of sound or video files, or of folders of them").needed();
const FROM_KEY: Param = Param::new("key", Kind::Text, "The key of the first with no note in its name (C1 or 36), the others going up from there");
const PLAYS: Param = Param::new("plays", Kind::Choice(|| vec!["zones", "slices"]), "Its zones, or the slices of its loop").needed();
const ZONE: Param = Param::new("zone", Kind::count(0, u32::MAX as i64), "A zone's number").needed();
const ZONES: Param = Param::new("zones", Kind::List(&Kind::INDEX), "The numbers of zones").needed();
/// What a zone has set, by what get_device zones calls it.
const SET_ZONE: &[Param] = &[
    DEVICE,
    ZONE,
    Param::new("sample", Kind::Text, "The whole path of its sound or video file"),
    Param::new("root", Kind::count(0, 127), "The key it plays at its own pitch: 60 is C3"),
    Param::new("keys", Kind::Numbers(&["lowest", "highest"]), "The keys it plays for"),
    Param::new("key_fade", Kind::Numbers(&["low", "high"]), "Over how many keys it fades at either end"),
    Param::new("velocities", Kind::Numbers(&["softest", "hardest"]), "Those it plays for, from 1 to 127"),
    Param::new("velocity_fade", Kind::Numbers(&["soft", "hard"]), "Over how many it fades at either end"),
    Param::new("tune", Kind::any("cents"), "How far it is moved from its pitch"),
    Param::new("tracking", Kind::any("percent"), "How far its pitch follows the keys"),
    SAMPLE_GAIN,
    Param::new("pan", Kind::within(-100.0, 100.0), "From left to right"),
    Param::new("start", Kind::from_zero("seconds"), "Where in the file it starts"),
    Param::new("end", Kind::from_zero("seconds"), "Where in the file it ends; 0 for the file's end"),
    Param::new("loop", Kind::Choice(|| LoopMode::ALL.map(LoopMode::key).to_vec()), "How it goes round while its note is held"),
    Param::new("loop_start", Kind::from_zero("seconds"), "Where in the file its loop starts"),
    Param::new("loop_end", Kind::from_zero("seconds"), "Where that ends; 0 where the zone does"),
    Param::new("loop_fade", Kind::from_zero("seconds"), "How long the loop's end fades into its start"),
    Param::new("robin", Kind::INDEX, "Zones of one such group take turns, a note each; 0 is none"),
    Param::new("choke", Kind::INDEX, "A note cuts off the others of its group; 0 is none"),
    Param::new("play", Kind::Choice(|| ZonePlay::ALL.map(ZonePlay::key).to_vec()), "As long as its note, its whole length, or when a note is let go"),
];
const SAMPLE_GAIN: Param = Param::new("gain", Kind::Number { least: -crate::model::Param::SAMPLE_GAIN as f64, most: crate::model::Param::SAMPLE_GAIN as f64, unit: "dB" }, "How much louder its sample is");
const CUTS: Param = Param::new("cuts", Kind::Choice(|| Cuts::ALL.into_iter().map(|c| c.key()).collect()), "What it is cut at").needed();
const CUTS_AT: Param = Param::new("at", Kind::List(&Kind::from_zero("seconds")), "With cuts hand: where, in the file");
const SENSITIVITY: Param = Param::new("sensitivity", Kind::within(0.0, 1.0), "The more, the fainter it is cut at").needed();
const PARTS: Param = Param::new("parts", Kind::count(1, MOST_SLICES as i64), "How many equal parts").needed();
const FIRST_KEY: Param = Param { needed: true, about: "The key of the first slice: C1 or 36", ..FROM_KEY };

pub static SAMPLER: Tool<Run> = Tool {
    name: "sampler",
    title: "Sampler's samples",
    about: "Lays samples out over the keys and velocities of a Sampler, or cuts one loop into slices, a key each. get_device zones tells them.",
    open: false,
    actions: &[
        changes("add", "adds samples as zones, or videos, whose picture shows as they play: each at the note in its name, or a key each; they are gone through in the background, and get_device zones says while they are", &[DEVICE, FILES, FROM_KEY], |app, _, args| {
            let key = args.get::<String>("key").map(|k| key(&k)).transpose()?;
            load(app, args, args.need("paths")?, key)
        }),
        changes("import", "takes an SFZ instrument in the place of the zones", &[DEVICE, PATH], |app, _, args| {
            let path = file(args)?;
            load(app, args, vec![path], None)
        }),
        changes("plays", "sets which of the two it plays; the other is kept", &[DEVICE, PLAYS], |app, _, args| {
            let sampler = sampler_mut(app, args)?;
            sampler.slices = args.need::<String>("plays")? == "slices";
            let step = if sampler.slices { "Play Slices" } else { "Play Zones" };
            app.did(step)
        }),
        changes("set_zone", "changes what is given of a zone", SET_ZONE, set_zone),
        changes("duplicate_zones", "copies zones; gives the copies' numbers", &[DEVICE, ZONES], |app, _, args| {
            let ids = zones(app, args)?;
            let sampler = sampler_mut(app, args)?;
            let copies: Vec<_> = ids.iter().filter_map(|n| sampler.zone(*n).cloned()).collect();
            let given = sampler.add(copies);
            app.step("Duplicate Zone");
            Ok(json!({ "zones": given }).into())
        }),
        changes("remove_zones", "takes zones out", &[DEVICE, ZONES], |app, _, args| {
            let gone = zones(app, args)?;
            sampler_mut(app, args)?.zones.retain(|z| !gone.contains(&z.id));
            app.did(if gone.len() == 1 { "Delete Zone" } else { "Delete Zones" })
        }),
        changes("clear_zones", "takes all of them out", &[DEVICE], |app, _, args| {
            sampler_mut(app, args)?.zones.clear();
            app.did("Delete Zones")
        }),
        changes("slice", "has it play this loop, or video, in slices", &[DEVICE, PATH], |app, _, args| {
            sampler_mut(app, args)?.slice(file(args)?);
            app.did("Load Loop")
        }),
        changes("cut", "sets where the loop is cut", &[DEVICE, CUTS, CUTS_AT], |app, _, args| {
            let slicing = &mut sampler_mut(app, args)?.slicing;
            slicing.cuts = Cuts::from_key(&args.need::<String>("cuts")?).ok_or("no such cuts")?;
            slicing.hand = args.get("at").unwrap_or_else(|| std::mem::take(&mut slicing.hand));
            app.did("Edit Slices")
        }),
        changes("sensitivity", "sets how faint a hit still cuts it", &[DEVICE, SENSITIVITY], |app, _, args| {
            sampler_mut(app, args)?.slicing.sensitivity = args.need("sensitivity")?;
            app.did("Edit Slices")
        }),
        changes("parts", "sets how many equal parts there are", &[DEVICE, PARTS], |app, _, args| {
            sampler_mut(app, args)?.slicing.parts = args.need("parts")?;
            app.did("Edit Slices")
        }),
        changes("first_key", "sets the key of the first slice, the others going up from it", &[DEVICE, FIRST_KEY], |app, _, args| {
            sampler_mut(app, args)?.slicing.first = key(&args.need::<String>("key")?)?;
            app.did("Edit Slices")
        }),
        changes("loop_gain", "sets how loud the loop itself is", &[DEVICE, SAMPLE_GAIN.needed()], |app, _, args| {
            sampler_mut(app, args)?.slicing.gain = args.need("gain")?;
            app.did("Edit Slices")
        }),
        changes("whole_slices", "has a slice play to its end however short its note is, or not", &[DEVICE, ON.needed()], |app, _, args| {
            sampler_mut(app, args)?.slicing.whole = args.on("on");
            app.did("Edit Slices")
        }),
    ],
};

fn sampler_mut<'a>(app: &'a mut App, args: &Args) -> Result<&'a mut Sampler, String> {
    app.device_mut(args)?.sampler.as_mut().ok_or_else(|| "this device has no zones".into())
}

/// The zones given, which there are.
fn zones(app: &mut App, args: &Args) -> Result<Vec<u32>, String> {
    let (ids, sampler): (Vec<u32>, _) = (args.need("zones")?, sampler_mut(app, args)?);
    match ids.iter().find(|n| sampler.zone(**n).is_none()) {
        Some(gone) => Err(no_zone(*gone)),
        None => Ok(ids),
    }
}

fn no_zone(id: u32) -> String {
    format!("no zone {id} (get_device zones lists them)")
}

/// Has files go into a Sampler, which goes on in the background.
fn load(app: &mut App, args: &Args, paths: Vec<PathBuf>, key: Option<u8>) -> Did {
    sampler_mut(app, args)?;
    if let Some(missing) = paths.iter().find(|p| !p.exists()) {
        return Err(format!("there is no {}", missing.display()));
    }
    let device = app.device_at(args)?.1.id;
    app.session.sampler_asked.push(crate::sampling::Asked { device, paths, key });
    Ok(json!({ "loading": true }).into())
}

fn set_zone(app: &mut App, _: &eframe::egui::Context, args: &Args) -> Did {
    something(args, &SET_ZONE[2..])?;
    let id = args.need("zone")?;
    let zone = sampler_mut(app, args)?.zone_mut(id).ok_or_else(|| no_zone(id))?;
    if let Some(path) = args.get::<PathBuf>("sample") {
        zone.media = Some(media(path));
    }
    zone.root = args.get("root").unwrap_or(zone.root);
    for (pair, name) in [(&mut zone.keys, "keys"), (&mut zone.key_fade, "key_fade"), (&mut zone.velocities, "velocities"), (&mut zone.velocity_fade, "velocity_fade")] {
        *pair = args.get::<[f64; 2]>(name).map_or(*pair, |given| given.map(|n| n.round() as u8));
    }
    for (value, name) in [(&mut zone.tune, "tune"), (&mut zone.track, "tracking"), (&mut zone.gain, "gain"), (&mut zone.pan, "pan")] {
        *value = args.get(name).unwrap_or(*value);
    }
    for (value, name) in [(&mut zone.start, "start"), (&mut zone.loop_start, "loop_start"), (&mut zone.loop_fade, "loop_fade")] {
        *value = args.get(name).unwrap_or(*value);
    }
    for (end, name) in [(&mut zone.end, "end"), (&mut zone.loop_end, "loop_end")] {
        *end = args.get::<f64>(name).map_or(*end, |at| (at > 0.0).then_some(at));
    }
    zone.robin = args.get("robin").unwrap_or(zone.robin);
    zone.choke = args.get("choke").unwrap_or(zone.choke);
    zone.looping = args.get::<String>("loop").and_then(|key| LoopMode::from_key(&key)).unwrap_or(zone.looping);
    zone.play = args.get::<String>("play").and_then(|key| ZonePlay::from_key(&key)).unwrap_or(zone.play);
    zone.tidy();
    app.did("Edit Zone")
}

const OSCILLATOR: Param = Param::new("oscillator", Kind::count(0, poly::OSC_COUNT as i64 - 1), "An oscillator, from 0").needed();
const TABLE: Param = Param::new("table", Kind::Choice(|| poly::TABLES.to_vec()), "Which wavetable").needed();
const ALGORITHM: Param = Param::new("algorithm", Kind::count(1, crate::model::fm::ALGORITHMS.len() as i64), "Which of the DX7's, from 1").needed();
const VOICE: Param = Param::new("voice", Kind::count(1, 32), "Which voice in the file, from 1 (get_library dx7_voices)").needed();
const PART: Param = Param::new("part", Kind::Choice(|| Part::ALL.into_iter().map(|p| p.key()).collect()), "Which of a Shaper's");
const MASK_POINT: Param = Param::new("number", Kind::count(1, mask::MOST as i64), "Which point of the path, from 1").needed();
const X: Param = Param::new("x", Kind::within(-150.0, 150.0), "How far right of the mask's middle, in percent of half the picture").needed();
const Y: Param = Param::new("y", Kind::within(-150.0, 150.0), "How far above the mask's middle, in percent of half the picture").needed();
const ROUND: Param = Param::new("curve", Kind::within(0.0, 100.0), "How round the path goes there, in percent");

pub static CONTENT: Tool<Run> = Tool {
    name: "device_content",
    title: "What devices are loaded with",
    about: "Loads sounds, voices and impulse responses into mms's own devices, draws a Mask's path and the curves of a Time, a Shaper and a Ducker.",
    open: false,
    actions: &[
        changes("wavetable", "has an oscillator of a Polysynth play a wavetable", &[DEVICE, OSCILLATOR, TABLE], |app, _, args| {
            app.own_device(args, "Polysynth")?;
            let (osc, name): (usize, String) = (args.need("oscillator")?, args.need("table")?);
            let table = poly::TABLES.iter().position(|t| *t == name).ok_or("no such wavetable")?;
            let device = app.device_mut(args)?;
            for (param, value) in [(poly::MODE, 1.0), (poly::TABLE, table as f32)] {
                let param = &mut device.params[poly::osc(osc, param)];
                param.value = param.normalize(value);
            }
            app.did("Wavetable")
        }),
        changes("oscillator_sample", "has an oscillator of a Polysynth play a sound file", &[DEVICE, OSCILLATOR, PATH], |app, _, args| {
            app.own_device(args, "Polysynth")?;
            app.device_mut(args)?.load_oscillator_sample(args.need("oscillator")?, file(args)?);
            done()
        }),
        changes("click_sample", "gives a Kick Synth a sound file as its click", &[DEVICE, PATH], |app, _, args| {
            let (at, id) = app.own_device(args, "Kick Synth")?;
            ui::kick_editor::load_click(app.project.track_mut(at).ok_or("no such track")?, id, file(args)?);
            app.did("Load Click Sample")
        }),
        changes("fm_algorithm", "joins the operators of an FM Synth as one of the DX7's algorithms does", &[DEVICE, ALGORITHM], |app, _, args| {
            let (at, id) = app.own_device(args, "FM Synth")?;
            ui::fm_editor::load_algorithm(app.project.track_mut(at).ok_or("no such track")?, id, args.need::<usize>("algorithm")? - 1, &mut app.session);
            done()
        }),
        changes("fm_voice", "has an FM Synth sound as a voice from a DX7's file (.syx); gives its name", &[DEVICE, PATH, VOICE], |app, _, args| {
            let (at, id) = app.own_device(args, "FM Synth")?;
            let voices = super::look::voices(args)?;
            let voice = voices.get(args.need::<usize>("voice")? - 1).ok_or_else(|| format!("there are {} voices in it", voices.len()))?;
            ui::fm_editor::load_voice(app.project.track_mut(at).ok_or("no such track")?, id, voice, &mut app.session);
            Ok(json!({ "name": voice.name }).into())
        }),
        changes("impulse", "gives a Reverb, or an Amp as its cabinet, a sound file as its impulse response", &[DEVICE, PATH], |app, _, args| {
            let device = app.device_mut(args)?;
            if !device.plays_impulse() {
                return Err(format!("device {} is no Reverb and no Amp but {}", device.id.0, device.name));
            }
            device.load_impulse(file(args)?);
            app.did("Load Impulse Response")
        }),
        changes("cycle_length", "sets how long a Time's cycle or a Shaper's shape is", &[DEVICE, PART, MOD_LENGTH.needed()], |app, _, args| {
            let length = length(app, args)?.ok_or("`length` is missing")?;
            if app.device_at(args)?.1.name == "Ducker" {
                return Err("only the Time device's cycle and a Shaper's shapes have a length of their own: a Ducker's curve is as long as its Length".into());
            }
            cycle_mut(app, args)?.set_length(length);
            app.did(if app.device_at(args)?.1.name == "Shaper" { "Shape Length" } else { "Time Length" })
        }),
        changes("add_cycle_point", "adds a point to a Time's cycle (`value` 1 plays the input as it comes, 0.5 a cycle back, 0 two), a Shaper's shape of `part` (0 to 1) or a Ducker's curve (`beat` from 0, the hit, to 1; `value` 1 as it comes, 0 down by the Amount); gives its index", &[DEVICE, PART, POINT_BEAT.needed(), POINT_VALUE.needed()], |app, _, args| {
            let (cycle, mut point) = (cycle_mut(app, args)?, new_point(args)?);
            point.beat = point.beat.min(cycle.length);
            let at = crate::model::insert_point(&mut cycle.points, point);
            app.step(cycle_step(app, args)?);
            Ok(json!({ "point": at }).into())
        }),
        changes("set_cycle_point", "changes what is given of a point there", &[DEVICE, PART, POINT, POINT_BEAT, POINT_VALUE, SHAPE, TENSION, HANDLES], |app, _, args| {
            let cycle = cycle_mut(app, args)?;
            let point = super::point_mut(&mut cycle.points, args)?;
            edit_point(point, args)?;
            point.beat = point.beat.min(cycle.length);
            crate::model::sort_points(&mut cycle.points);
            app.did(cycle_step(app, args)?)
        }),
        changes("remove_cycle_point", "takes a point there away", &[DEVICE, PART, POINT], |app, _, args| {
            remove_point(&mut cycle_mut(app, args)?.points, args)?;
            app.did(cycle_step(app, args)?)
        }),
        changes("add_mask_point", "adds a point to a Mask's path after that one; gives its number", &[DEVICE, MASK_POINT, X, Y, ROUND], |app, _, args| {
            let (at, id, point) = mask_point(app, args)?;
            let part = |name: &str| args.get(name).unwrap_or(0.0) / 100.0;
            if !app.project.track_mut(at).ok_or("no such track")?.add_mask_point(id, point + 1, mask::Point { x: part("x"), y: part("y"), curve: part("curve") }) {
                return Err(format!("a path has {} points at most", mask::MOST));
            }
            app.step("Add Mask Point");
            Ok(json!({ "number": point + 2 }).into())
        }),
        changes("move_mask_point", "moves a point of a Mask's path", &[DEVICE, MASK_POINT, X, Y, ROUND], |app, _, args| {
            let (at, device, point) = mask_point(app, args)?;
            for (field, name) in [(mask::POINT_X, "x"), (mask::POINT_Y, "y"), (mask::POINT_CURVE, "curve")] {
                if let Some(value) = args.get(name) {
                    app.project.track_mut(at).ok_or("no such track")?.place(ParamTarget::Device { device, param: mask::point(point, field) }, value, app.session.transport.playhead);
                }
            }
            app.did("Move Mask Point")
        }),
        changes("remove_mask_point", "takes a point of a Mask's path away", &[DEVICE, MASK_POINT], |app, _, args| {
            let (at, id, point) = mask_point(app, args)?;
            if !app.project.track_mut(at).ok_or("no such track")?.remove_mask_point(id, point) {
                return Err(format!("a path keeps {} points", mask::LEAST));
            }
            app.did("Remove Mask Point")
        }),
        changes("show_handles", "shows the handles of a Mask or a Transform over the picture in the Preview, or hides them", &[DEVICE, ON.needed()], |app, _, args| {
            let (_, device) = app.device_at(args)?;
            if !device.is_placed() {
                return Err(format!("device {} is no Mask and no Transform but {}", device.id.0, device.name));
            }
            let id = device.id;
            app.session.placing = args.on("on").then_some(id).or(app.session.placing.filter(|other| *other != id));
            done()
        }),
        changes("pick_key_color", "has the user's next click on the picture in the Preview pick a Chroma Key's colour", &[DEVICE, ON.needed()], |app, _, args| {
            let (_, id) = app.own_device(args, "Chroma Key")?;
            app.session.key_pick = args.on("on").then_some(id);
            done()
        }),
    ],
};

fn part(args: &Args) -> Result<usize, String> {
    let key = args.get::<String>("part").ok_or("`part` is missing: a Shaper has a shape for each")?;
    Part::from_key(&key).map(|p| p as usize).ok_or_else(|| "it has no such part".into())
}

fn cycle_mut<'a>(app: &'a mut App, args: &Args) -> Result<&'a mut crate::model::Cycle, String> {
    let device = app.device_mut(args)?;
    if !device.shapes.is_empty() {
        return device.shapes.get_mut(part(args)?).ok_or_else(|| "it has no such part".into());
    }
    device.cycle.as_mut().ok_or_else(|| "only the Time device has a cycle, a Shaper shapes and a Ducker a curve".into())
}

/// What a change of a device's cycle is called in the history, as where the user draws it.
fn cycle_step(app: &App, args: &Args) -> Result<&'static str, String> {
    Ok(match app.device_at(args)?.1.name.as_str() {
        "Ducker" => "Edit Ducker Curve",
        "Shaper" => "Edit Shape",
        _ => "Edit Time",
    })
}

/// Where the Mask given is, and which point of its path is given.
fn mask_point(app: &App, args: &Args) -> Result<(Uid, Uid, usize), String> {
    let (track, device) = app.device_at(args)?;
    if !device.is_mask() {
        return Err(format!("device {} is no Mask but {}", device.id.0, device.name));
    }
    let (number, count) = (args.need::<usize>("number")?, track.mask_points(device.id));
    if number > count {
        return Err(format!("the path has {count} points"));
    }
    let (at, id) = app.device_place(args)?;
    Ok((at, id, number - 1))
}
