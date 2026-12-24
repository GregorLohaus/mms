//! Devices: what makes and changes the sound and the picture of a track, and what each has besides
//! its parameters.

use eframe::egui;
use serde_json::json;

use super::arrange::{HANDLES, POINT_BEAT, POINT_VALUE, SHAPE, TENSION};
use super::{App, DEVICE, Gives, ON, PARAM, PATH, Reply, Run, TARGET, TARGET_DEVICE, TARGET_RETURN, TRACK, changes, loses};
use crate::mcp::tool::{Args, Kind, Param, Tool};
use crate::model::{Device, DeviceKind, ModSource, Uid, follow};

const NAME: Param = Param::new("name", Kind::Choice(|| DeviceKind::ALL.into_iter().flat_map(|k| Device::catalog(k)).copied().collect()), "Which of mms's own devices").needed();
const OUTPUT_OF: Param = Param::new("output_of", Kind::Id, "Puts it in the parallel chain on an output of this device, by its id, rather than in the track's chain");
const OUTPUT: Param = Param::new("output", Kind::count(1, 64), "With output_of: which output, from 1");
const PLUGIN: Param = Param::new("plugin", Kind::Text, "What the plugin is called (get_library plugins)").needed();
const FORMAT: Param = Param::new("format", Kind::Choice(|| vec!["clap", "vst3", "au", "ofx"]), "Which of several of that name");
const POSITION: Param = Param::new("position", Kind::count(1, 1000), "Its place in the chain, from 1; without it, the last it fits");
const VALUE: Param = Param::new("value", Kind::within(0.0, 1.0), "The value, from the parameter's lowest (0) to its highest (1); get_device says what each means").needed();
const WHAT: Param = Param::new("what", Kind::Choice(|| vec!["device", "modulators"]), "The device, or only its modulators").needed();
const WHICH_OUTPUT: Param = Param { needed: true, about: "Which output, from 1", ..OUTPUT };
const DEVICES_: Param = Param::new("devices", Kind::List(&Kind::Id), "The ids of devices of one track").needed();
const AFTER: Param = Param::new("after", Kind::Id, "The device they go after, by its id; without it, the last places they fit");
const KEY_SOURCE: Param = Param::new("source", Kind::Text, "What it listens to, by its key (get_library audio_sources), on another track than its own but for a Visualizer");
const PICTURE_OF: Param = Param::new("from_track", Kind::Id, "The track whose picture it is, by its id");
const INPUT: Param = Param::new("input", Kind::Text, "What the input is called (get_device inputs)").needed();

pub static DEVICES: Tool<Run> = Tool {
    name: "devices",
    title: "Devices",
    about: "Adds, moves and sets the devices of tracks: instruments, effects and plugins. get_state lists them, get_device tells of one.",
    open: false,
    actions: &[
        changes("add", "adds one of mms's own devices; gives its id", &[TRACK, NAME, OUTPUT_OF, OUTPUT], Run::Does(add)),
        changes("add_plugin", "adds a plugin; gives its id", &[TRACK, PLUGIN, FORMAT], Run::Says("add-plugin {#track} {plugin} {format}", Gives::Number("device"))),
        changes("set_param", "sets a parameter; gives what it is then", &[DEVICE, PARAM.needed(), VALUE], Run::Says("set-param {device} {param} {value}", Gives::Text("is"))),
        changes("enable", "turns a device on or off", &[DEVICE, ON.needed()], Run::Says("device-enable {device} {on}", Gives::Nothing)),
        changes("remove", "takes a device away", &[DEVICE], Run::Says("remove-device {device}", Gives::Nothing)),
        changes("move", "moves a device to another place in its track's chain, or into the parallel chain on an output", &[DEVICE, OUTPUT_OF, OUTPUT, POSITION], Run::Does(move_device)),
        changes("key_input", "has a device that listens to another sound (a sidechain) listen to that one; without it, to none", &[DEVICE, KEY_SOURCE], Run::Does(key_input)),
        changes("picture_input", "gives an OFX effect the picture of another track as an input; without it, none", &[DEVICE, INPUT, PICTURE_OF], Run::Says("set-input {device} {input} {#from_track}", Gives::Nothing)),
        changes("select", "picks devices in the device panel and no others", &[DEVICES_], Run::Says("select-devices {devices}", Gives::Nothing)),
        changes("copy", "copies devices with all that is in them; gives their names", &[DEVICES_], Run::Does(|app, ctx, args| on_picked(app, ctx, args, "copy-devices"))),
        changes("cut", "copies devices and takes them away", &[DEVICES_], Run::Does(|app, ctx, args| on_picked(app, ctx, args, "cut-devices"))),
        changes("paste", "adds the copied devices to a track; gives the new ones' ids", &[TRACK, AFTER], Run::Does(paste)),
        changes("open_editor", "opens a device's editor, a plugin's in a window of its own", &[DEVICE], Run::Says("editor {device} open", Gives::Nothing)),
        changes("close_editor", "closes it", &[DEVICE], Run::Says("editor {device} close", Gives::Nothing)),
        changes("show_output", "shows the parallel chain on an output in the device panel, or folds it", &[DEVICE, WHICH_OUTPUT, ON.needed()], Run::Does(show_output)),
        changes("fold", "folds a device in the device panel to its name, or its modulators to a strip", &[DEVICE, WHAT, ON.needed()], Run::Says("device-fold {device} {what} {on}", Gives::Nothing)),
        changes("reload_plugin", "starts a plugin that has crashed again", &[DEVICE], Run::Says("plugin-reload {device}", Gives::Nothing)),
        changes("restart_ofx", "starts an OFX effect's own process again", &[DEVICE], Run::Says("ofx-restart {device}", Gives::Nothing)),
        changes("own_process", "runs every instance of that plugin in a process of its own, or not", &[DEVICE, ON.needed()], Run::Does(own_process)),
    ],
};

/// `device output` of the parallel chain an action is about, if it is about one.
fn branch(args: &Args, device: &str) -> Result<Option<[String; 2]>, String> {
    match (args.get::<u64>(device), args.get::<usize>("output")) {
        (Some(id), Some(output)) => Ok(Some([id.to_string(), output.to_string()])),
        (None, None) => Ok(None),
        _ => Err(format!("`{device}` and `output` go together")),
    }
}

fn add(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    let mut words = app.words("add-device {#track} {name}", args)?;
    if let Some(branch) = branch(args, "output_of")? {
        words.push("output".into());
        words.extend(branch);
    }
    app.say(ctx, &words, Gives::Number("device"))
}

fn move_device(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    let mut words = app.words("device-chain {device}", args)?;
    match branch(args, "output_of")? {
        Some(branch) => words.extend(branch),
        None => words.push("main".into()),
    }
    words.extend(args.raw("position").map(|p| p.to_string()));
    app.say(ctx, &words, Gives::Nothing)
}

fn key_input(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    listen(app, ctx, args, "sidechain {device}", KEY_SOURCE)
}

fn followed_sound(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    listen(app, ctx, args, "modulator {device} {modulator} sound", FOLLOWED)
}

/// The socket's `command` with the source an action has something listen to, given as `param`.
fn listen(app: &mut App, ctx: &egui::Context, args: &Args, command: &str, param: Param) -> Result<Reply, String> {
    let mut words = app.words(command, args)?;
    match args.get::<String>(param.name) {
        Some(source) => words.extend(["from".into(), source]),
        None => words.push("none".into()),
    }
    app.say(ctx, &words, Gives::Nothing)
}

/// `command` for the devices that are given: the socket has it for those that are picked.
fn on_picked(app: &mut App, ctx: &egui::Context, args: &Args, command: &str) -> Result<Reply, String> {
    app.say(ctx, &app.words("select-devices {devices}", args)?, Gives::Nothing)?;
    app.say(ctx, &[command.to_string()], Gives::Text("copied"))
}

fn paste(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    let after = if args.raw("after").is_some() { "after {after}" } else { "" };
    let words = app.words(&format!("paste-devices {{#track}} {after}"), args)?;
    app.say(ctx, &words, Gives::Numbers("devices"))
}

fn show_output(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    let mut words = app.words("outputs {device} {output}", args)?;
    words.push(if args.on("on") { "open" } else { "close" }.into());
    app.say(ctx, &words, Gives::Nothing)
}

fn own_process(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    let mut words = app.words("plugin-process {device}", args)?;
    words.push(if args.on("on") { "own" } else { "shared" }.into());
    app.say(ctx, &words, Gives::Nothing)
}

const PRESET: Param = Param::new("name", Kind::Text, "The preset's name").needed();

pub static PRESETS: Tool<Run> = Tool {
    name: "presets",
    title: "Presets",
    about: "Loads and keeps presets of mms's own devices. get_device presets lists them.",
    open: false,
    actions: &[
        changes("load", "sets a device to a preset; tells what of it couldn't be had here", &[DEVICE, PRESET], Run::Says("preset {device} load {name}", Gives::Text("missing"))),
        changes("next", "goes to the next preset; gives its name", &[DEVICE], Run::Says("preset {device} next", Gives::Text("name"))),
        changes("previous", "goes to the one before", &[DEVICE], Run::Says("preset {device} previous", Gives::Text("name"))),
        loses("save", "keeps how a device is set as a preset of the user's, over one of that name; gives its file", &[DEVICE, PRESET], Run::Says("preset {device} save {name}", Gives::Text("path"))),
        loses("delete", "deletes one of the user's presets", &[DEVICE, PRESET], Run::Says("preset {device} delete {name}", Gives::Nothing)),
    ],
};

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
        changes("add", "adds one, a bar long without length; gives its index", &[DEVICE, MOD_LENGTH], Run::Says("modulator {device} add {length}", Gives::Number("modulator"))),
        changes("remove", "takes one away", &[DEVICE, MODULATOR], Run::Says("modulator {device} {modulator} remove", Gives::Nothing)),
        changes("length", "sets how long its curve is", &[DEVICE, MODULATOR, MOD_LENGTH.needed()], Run::Says("modulator {device} {modulator} length {length}", Gives::Nothing)),
        changes("source", "sets what drives it", &[DEVICE, MODULATOR, SOURCE], Run::Says("modulator {device} {modulator} source {source}", Gives::Nothing)),
        changes("sound", "has one whose source is audio follow that sound; without it, its own track's, or on a Visualizer what it draws", &[DEVICE, MODULATOR, FOLLOWED], Run::Does(followed_sound)),
        changes("band", "has it follow only a part of the sound", &[DEVICE, MODULATOR, BAND], Run::Says("modulator {device} {modulator} band {band}", Gives::Nothing)),
        changes("set", "sets how it follows the sound", &[DEVICE, MODULATOR, SETTING, SET_TO], Run::Says("modulator {device} {modulator} set {setting} {to}", Gives::Nothing)),
        changes("map", "has it move a parameter", &[DEVICE, MODULATOR, TARGET, TARGET_RETURN, TARGET_DEVICE, PARAM, AMOUNT], Run::Says("modulator {device} {modulator} map {target} {amount}", Gives::Nothing)),
        changes("unmap", "has it leave a parameter alone again", &[DEVICE, MODULATOR, TARGET, TARGET_RETURN, TARGET_DEVICE, PARAM], Run::Says("modulator {device} {modulator} unmap {target}", Gives::Nothing)),
        changes("mapping", "has what the user turns next be mapped to it, or stops that", &[DEVICE, MODULATOR, ON.needed()], Run::Says("modulator {device} {modulator} mapping {on}", Gives::Nothing)),
        changes("add_point", "adds a point to its curve; gives its index", &[DEVICE, MODULATOR, Param { needed: true, ..POINT_BEAT }, Param { needed: true, ..POINT_VALUE }], Run::Says("modulator {device} {modulator} point add {beat} {value}", Gives::Number("point"))),
        changes(
            "set_point",
            "changes what is given of a point",
            &[DEVICE, MODULATOR, POINT, POINT_BEAT, POINT_VALUE, SHAPE, TENSION, HANDLES],
            Run::Says("modulator {device} {modulator} point set {point} beat={beat} value={value} shape={shape} tension={tension} handles={handles}", Gives::Nothing),
        ),
        changes("remove_point", "takes a point away", &[DEVICE, MODULATOR, POINT], Run::Says("modulator {device} {modulator} point remove {point}", Gives::Nothing)),
    ],
};

const STEPS: Param = Param::new("length", Kind::count(1, crate::model::Pattern::MAX as i64), "How many steps play").needed();
const STEP: Param = Param::new("step", Kind::count(0, crate::model::Pattern::MAX as i64 - 1), "A step, from 0").needed();
const PLAY: Param = Param::new("play", Kind::Text, "A note (C1 or 36; an Arpeggiator's is note, as its keys say which), rest, or tie to hold the note before").needed();
const ACCENT: Param = Param::new("accent", Kind::Flag, "Louder and brighter");
const SLIDE: Param = Param::new("slide", Kind::Flag, "Glides into the next note");
const STEP_VELOCITY: Param = Param::new("velocity", Kind::count(1, crate::model::Step::HARDEST as i64), "How hard, in percent of the key's").needed();
const RATCHET: Param = Param::new("times", Kind::count(1, crate::model::Step::MOST_RATCHET as i64), "How often it is struck within the step").needed();
const SEMITONES: Param = Param::new("semitones", Kind::count(-crate::model::Step::FURTHEST as i64, crate::model::Step::FURTHEST as i64), "How far from the key").needed();
const SEED: Param = Param::new("seed", Kind::count(0, u32::MAX as i64), "The same number gives the same pattern");
const BY: Param = Param::new("by", Kind::count(-127, 127), "How far: steps to the right, or semitones up; less than 0 the other way").needed();

pub static PATTERN: Tool<Run> = Tool {
    name: "step_pattern",
    title: "Step patterns",
    about: "Writes the steps an Acid Synth plays, or those an Arpeggiator plays its keys by. get_device pattern tells them.",
    open: false,
    actions: &[
        changes("step", "sets what a step plays", &[DEVICE, STEP, PLAY, ACCENT, SLIDE], Run::Says("pattern {device} step {step} {play} {accent=accent} {slide=slide}", Gives::Nothing)),
        changes("accent", "accents an Acid Synth's step or not", &[DEVICE, STEP, ON.needed()], Run::Says("pattern {device} accent {step} {on}", Gives::Nothing)),
        changes("slide", "has an Acid Synth's step glide into the next or not", &[DEVICE, STEP, ON.needed()], Run::Says("pattern {device} slide {step} {on}", Gives::Nothing)),
        changes("velocity", "sets how hard an Arpeggiator's step is struck", &[DEVICE, STEP, STEP_VELOCITY], Run::Says("pattern {device} velocity {step} {velocity}", Gives::Nothing)),
        changes("ratchet", "has an Arpeggiator's step struck several times", &[DEVICE, STEP, RATCHET], Run::Says("pattern {device} ratchet {step} {times}", Gives::Nothing)),
        changes("semitones", "has an Arpeggiator's step play higher or lower than its key", &[DEVICE, STEP, SEMITONES], Run::Says("pattern {device} semitones {step} {semitones}", Gives::Nothing)),
        changes("length", "sets how many steps play", &[DEVICE, STEPS], Run::Says("pattern {device} length {length}", Gives::Nothing)),
        changes("double", "makes it twice as long, repeating it", &[DEVICE], Run::Says("pattern {device} double", Gives::Nothing)),
        changes("shift", "moves the steps along, round the end", &[DEVICE, BY], Run::Says("pattern {device} shift {by}", Gives::Nothing)),
        changes("transpose", "moves an Acid Synth's notes up or down", &[DEVICE, BY], Run::Says("pattern {device} transpose {by}", Gives::Nothing)),
        changes("random", "makes a pattern up", &[DEVICE, SEED], Run::Says("pattern {device} random {seed}", Gives::Nothing)),
        changes("clear", "empties it, or has every step of an Arpeggiator play the same again", &[DEVICE], Run::Says("pattern {device} clear", Gives::Nothing)),
    ],
};

use crate::model::drum_machine::{MAX_STEPS, PADS, PATTERNS, Source};

const PAD: Param = Param::new("pad", Kind::count(1, PADS as i64), "A pad, from 1").needed();
const PAD_NAME: Param = Param::new("name", Kind::Text, "What the pad is called").needed();
const NOTE: Param = Param::new("note", Kind::Text, "A note: C1 or 36").needed();
const PAD_SOURCE: Param = Param::new("source", Kind::Choice(|| Source::ALL.into_iter().map(|s| s.key()).collect()), "What the pad plays").needed();
const CHOKE: Param = Param::new("choke", Kind::count(0, 4), "The group whose pads cut each other off; 0 is none").needed();
const PAD_PARAM: Param = Param::new("param", Kind::Text, "What the parameter of the pad's synth is called").needed();
const PAD_VALUE: Param = Param::new("value", Kind::any("the parameter's own unit"), "What it is set to").needed();
const PAD_PRESET: Param = Param::new("preset", Kind::Text, "A preset of the pad's synth").needed();
const KIT_PATTERN: Param = Param::new("pattern", Kind::count(1, PATTERNS as i64), "A pattern, from 1").needed();
const KIT_STEPS: Param = Param::new("length", Kind::count(1, MAX_STEPS as i64), "How many steps it has").needed();
const LINE: Param = Param::new("steps", Kind::Text, "A character for each step: . is off, o soft, x normal, X an accent").needed();
const KIT_STEP: Param = Param::new("step", Kind::count(1, MAX_STEPS as i64), "A step, from 1").needed();
const LEVEL: Param = Param::new("level", Kind::Choice(|| vec![".", "o", "x", "X"]), "Off, soft, normal or an accent").needed();

pub static KIT: Tool<Run> = Tool {
    name: "drum_kit",
    title: "Drum Machine's kit",
    about: "Sets up the pads of a Drum Machine and writes its patterns. get_device kit tells them.",
    open: false,
    actions: &[
        changes("pad_name", "names a pad", &[DEVICE, PAD, PAD_NAME], Run::Says("kit {device} pad {pad} name {name}", Gives::Nothing)),
        changes("pad_note", "sets the note that plays a pad", &[DEVICE, PAD, NOTE], Run::Says("kit {device} pad {pad} note {note}", Gives::Nothing)),
        changes("pad_source", "sets what a pad plays: a synth or a sample", &[DEVICE, PAD, PAD_SOURCE], Run::Says("kit {device} pad {pad} source {source}", Gives::Nothing)),
        changes("pad_choke", "has a pad cut off the others of a group", &[DEVICE, PAD, CHOKE], Run::Says("kit {device} pad {pad} choke {choke}", Gives::Nothing)),
        changes("pad_param", "sets a parameter of a pad's synth", &[DEVICE, PAD, PAD_PARAM, PAD_VALUE], Run::Says("kit {device} pad {pad} set {param} {value}", Gives::Nothing)),
        changes("pad_preset", "has a pad's synth sound as a preset; tells what couldn't be found", &[DEVICE, PAD, PAD_PRESET], Run::Says("kit {device} pad {pad} preset {preset}", Gives::Text("missing"))),
        changes("pad_sample", "has a pad play a sound file", &[DEVICE, PAD, PATH], Run::Says("kit {device} pad {pad} sample {path}", Gives::Text("missing"))),
        changes("open_pad", "opens the editor of a pad's synth", &[DEVICE, PAD], Run::Says("kit {device} pad {pad} editor open", Gives::Nothing)),
        changes("close_pad", "closes it", &[DEVICE, PAD], Run::Says("kit {device} pad {pad} editor close", Gives::Nothing)),
        changes("add_pattern", "adds an empty pattern; tells its number and note", &[DEVICE], Run::Says("kit {device} pattern add", Gives::Text("added"))),
        changes("pattern_line", "writes all the steps of a pad in a pattern", &[DEVICE, KIT_PATTERN, PAD, LINE], Run::Says("kit {device} pattern {pattern} line {pad} {steps}", Gives::Nothing)),
        changes("pattern_step", "sets one step", &[DEVICE, KIT_PATTERN, PAD, KIT_STEP, LEVEL], Run::Says("kit {device} pattern {pattern} step {pad} {step} {level}", Gives::Nothing)),
        changes("pattern_length", "sets how many steps a pattern has", &[DEVICE, KIT_PATTERN, KIT_STEPS], Run::Says("kit {device} pattern {pattern} length {length}", Gives::Nothing)),
        changes("pattern_note", "sets the note that plays a pattern", &[DEVICE, KIT_PATTERN, NOTE], Run::Says("kit {device} pattern {pattern} note {note}", Gives::Nothing)),
        changes("double_pattern", "makes a pattern twice as long, repeating it", &[DEVICE, KIT_PATTERN], Run::Says("kit {device} pattern {pattern} double", Gives::Nothing)),
        changes("duplicate_pattern", "copies a pattern; tells the copy's number and note", &[DEVICE, KIT_PATTERN], Run::Says("kit {device} pattern {pattern} duplicate", Gives::Text("added"))),
        changes("clear_pattern", "empties a pattern", &[DEVICE, KIT_PATTERN], Run::Says("kit {device} pattern {pattern} clear", Gives::Nothing)),
        changes("remove_pattern", "takes a pattern away", &[DEVICE, KIT_PATTERN], Run::Says("kit {device} pattern {pattern} remove", Gives::Nothing)),
        changes("play_pattern", "plays a pattern until stop_pattern, in the open editor", &[DEVICE, KIT_PATTERN], Run::Says("kit {device} pattern {pattern} play", Gives::Nothing)),
        changes("stop_pattern", "stops it", &[DEVICE, KIT_PATTERN], Run::Says("kit {device} pattern {pattern} stop", Gives::Nothing)),
    ],
};

use crate::model::sampler::{Cuts, MOST_SLICES};

const FILES: Param = Param::new("paths", Kind::List(&Kind::Text), "The whole paths of sound files, or of folders of them").needed();
const FROM_KEY: Param = Param::new("key", Kind::Text, "The key for the first of those with no note in their names (C1 or 36), the others going up from there");
const PLAYS: Param = Param::new("plays", Kind::Choice(|| vec!["zones", "slices"]), "Its zones, or the slices of its loop").needed();
const ZONE: Param = Param::new("zone", Kind::count(0, u32::MAX as i64), "A zone's number").needed();
const ZONES: Param = Param::new("zones", Kind::List(&Kind::INDEX), "The numbers of zones").needed();
const ZONE_SETTINGS: Param = Param::new(
    "settings",
    Kind::List(&Kind::Text),
    "Each as name=value, or name= for what a new zone has: root=C3, keys=C2,E3, keyFade=0,2, velocities=1,80, velocityFade=0,20, tune (cents), track (percent), gain (dB), pan (-100 to 100), start, end, loop=off|forward|ping-pong|until-release, loopStart, loopEnd, loopFade (seconds of the file), robin and choke (groups, from 1), play=held|whole|release, or alone sample=<whole path>",
)
.needed();
const CUTS: Param = Param::new("cuts", Kind::Choice(|| Cuts::ALL.into_iter().map(|c| c.key()).collect()), "At its hits, into equal parts, or by hand").needed();
const CUTS_AT: Param = Param::new("at", Kind::List(&Kind::from_zero("seconds")), "With cuts hand: where, in the file");
const SENSITIVITY: Param = Param::new("sensitivity", Kind::within(0.0, 1.0), "The more, the fainter a hit it is cut at").needed();
const PARTS: Param = Param::new("parts", Kind::count(1, MOST_SLICES as i64), "How many equal parts").needed();
const FIRST_KEY: Param = Param { needed: true, about: "The key of the first slice: C1 or 36", ..FROM_KEY };

pub static SAMPLER: Tool<Run> = Tool {
    name: "sampler",
    title: "Sampler's samples",
    about: "Lays samples out over the keys and velocities of a Sampler, or cuts one loop into slices, a key each. get_device zones tells them.",
    open: false,
    actions: &[
        changes("add", "adds samples as zones: each at the note in its name, or a key each; they are gone through in the background, and get_device zones says while they are", &[DEVICE, FILES, FROM_KEY], Run::Does(add_samples)),
        changes("import", "takes an SFZ instrument in the place of the zones", &[DEVICE, PATH], Run::Says("sampler {device} import {path}", Gives::Nothing)),
        changes("plays", "sets which of the two it plays; the other is kept", &[DEVICE, PLAYS], Run::Says("sampler {device} {plays}", Gives::Nothing)),
        changes("set_zone", "sets what is given of a zone", &[DEVICE, ZONE, ZONE_SETTINGS], Run::Says("sampler {device} zone {zone} {settings}", Gives::Nothing)),
        changes("duplicate_zones", "copies zones; gives the copies' numbers", &[DEVICE, ZONES], Run::Says("sampler {device} duplicate {zones}", Gives::Numbers("zones"))),
        changes("remove_zones", "takes zones out", &[DEVICE, ZONES], Run::Says("sampler {device} remove {zones}", Gives::Nothing)),
        changes("clear_zones", "takes all of them out", &[DEVICE], Run::Says("sampler {device} clear", Gives::Nothing)),
        changes("slice", "has it play this loop in slices", &[DEVICE, PATH], Run::Says("sampler {device} slice {path}", Gives::Nothing)),
        changes("cut", "sets where the loop is cut", &[DEVICE, CUTS, CUTS_AT], Run::Says("sampler {device} cut {cuts} {at}", Gives::Nothing)),
        changes("sensitivity", "sets how faint a hit still cuts it", &[DEVICE, SENSITIVITY], Run::Says("sampler {device} sensitivity {sensitivity}", Gives::Nothing)),
        changes("parts", "sets how many equal parts there are", &[DEVICE, PARTS], Run::Says("sampler {device} parts {parts}", Gives::Nothing)),
        changes("first_key", "sets the key of the first slice, the others going up from it", &[DEVICE, FIRST_KEY], Run::Says("sampler {device} first {key}", Gives::Nothing)),
        changes("whole_slices", "has a slice play to its end however short its note is, or not", &[DEVICE, ON.needed()], Run::Says("sampler {device} whole {on}", Gives::Nothing)),
    ],
};

fn add_samples(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    let from = if args.raw("key").is_some() { "on {key}" } else { "" };
    let words = app.words(&format!("sampler {{device}} add {{paths}} {from}"), args)?;
    app.say(ctx, &words, Gives::Nothing)
}

const OSCILLATOR: Param = Param::new("oscillator", Kind::count(0, crate::model::poly::OSC_COUNT as i64 - 1), "An oscillator, from 0").needed();
const TABLE: Param = Param::new("table", Kind::Choice(|| crate::model::poly::TABLES.to_vec()), "Which wavetable").needed();
const CYCLE_LENGTH: Param = Param { needed: true, ..MOD_LENGTH };

pub static CONTENT: Tool<Run> = Tool {
    name: "device_content",
    title: "What devices are loaded with",
    about: "Loads samples, wavetables and impulse responses into mms's own devices, and draws the Time device's cycle.",
    open: false,
    actions: &[
        changes("wavetable", "has an oscillator of a Polysynth play a wavetable", &[DEVICE, OSCILLATOR, TABLE], Run::Does(|app, _, args| on_device(app, args, "Polysynth", |app, t, id| app.set_table(t, id, args.need("oscillator")?, &args.need::<String>("table")?)))),
        changes("oscillator_sample", "has an oscillator of a Polysynth play a sound file", &[DEVICE, OSCILLATOR, PATH], Run::Does(|app, _, args| on_device(app, args, "Polysynth", |app, t, id| app.load_oscillator(t, id, args.need("oscillator")?, args.need("path")?)))),
        changes("click_sample", "gives a Kick Synth a sound file as its click", &[DEVICE, PATH], Run::Does(|app, _, args| on_device(app, args, "Kick Synth", |app, t, id| app.load_click(t, id, args.need("path")?)))),
        changes("impulse", "gives a Reverb, or an Amp as its cabinet, a sound file as its impulse response", &[DEVICE, PATH], Run::Says("impulse {device} {path}", Gives::Nothing)),
        changes("cycle_length", "sets how long the Time device's cycle is", &[DEVICE, CYCLE_LENGTH], Run::Says("cycle {device} length {length}", Gives::Nothing)),
        changes("add_cycle_point", "adds a point to the cycle: 0.5 is its start, 1 its end and 0 the start of the one before; gives its index", &[DEVICE, Param { needed: true, ..POINT_BEAT }, Param { needed: true, ..POINT_VALUE }], Run::Says("cycle {device} point add {beat} {value}", Gives::Number("point"))),
        changes("remove_cycle_point", "takes a point of the cycle away", &[DEVICE, POINT], Run::Says("cycle {device} point remove {point}", Gives::Nothing)),
        changes("pick_key_color", "has the user's next click on the picture in the Preview pick a Chroma Key's colour", &[DEVICE, ON.needed()], Run::Says("key-pick {device} {on}", Gives::Nothing)),
    ],
};

/// Does something with a device that has to be mms's own `name`, by its track's index and its id.
fn on_device(app: &mut App, args: &Args, name: &str, act: impl FnOnce(&mut App, usize, Uid) -> Result<(), String>) -> Result<Reply, String> {
    let (track, device) = app.device_at(args)?;
    if device.name != name || device.plugin.is_some() {
        return Err(format!("device {} is no {name} but {}", device.id.0, device.name));
    }
    let id = device.id;
    let t = app.project.track_index(track.id).ok_or("the master track can't have that")?;
    act(app, t, id)?;
    Ok(json!({ "done": true }).into())
}
