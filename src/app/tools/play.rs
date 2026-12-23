//! Playing: the transport, the Clip Launcher, MIDI and listening to a file.

use super::{BEAT, Gives, ON, PATH, Run, TRACK, changes, reads};
use crate::mcp::tool::{Kind, Param, Tool};

const LOOP_START: Param = Param::new("start", Kind::from_zero("beats"), "Where the loop starts; as it is without it and end");
const LOOP_END: Param = Param::new("end", Kind::from_zero("beats"), "Where the loop ends");

pub static TRANSPORT: Tool<Run> = Tool {
    name: "transport",
    title: "Play and record",
    about: "Plays, stops and records the song.",
    open: false,
    actions: &[
        changes("play", "plays on from the playhead", &[], Run::Says("play", Gives::Nothing)),
        changes("pause", "pauses, the playhead staying where it is", &[], Run::Says("pause", Gives::Nothing)),
        changes("stop", "stops, and goes back to where it was played from; when it was stopped already, to the start", &[], Run::Says("stop", Gives::Nothing)),
        changes("seek", "moves the playhead", &[BEAT], Run::Says("seek {beat}", Gives::Nothing)),
        changes("loop", "turns the loop on or off", &[ON.needed(), LOOP_START, LOOP_END], Run::Says("loop {on} {start} {end}", Gives::Nothing)),
        changes("record", "starts or stops recording: MIDI into the selected track, and each armed track with an input into an audio clip", &[ON.needed()], Run::Says("record {on}", Gives::Nothing)),
    ],
};

const ROW: Param = Param::new("row", Kind::INDEX, "A row of slots, from 0").needed();
const ENTRY: Param = Param::new("entry", Kind::Id, "A clip in the clip bank, by its id there (get_song bank)").needed();
const TO_TRACK: Param = Param::new("to_track", Kind::Id, "The track it goes to, by its id").needed();
const TO_ROW: Param = Param::new("to_row", Kind::INDEX, "The row it goes to").needed();
const COPY: Param = Param::new("copy", Kind::Flag, "Leaves it where it is too");
const TOGGLE: Param = Param::new("toggle", Kind::Flag, "Stops it if it plays");
const GROUP: Param = Param::new("track", Kind::Id, "A group's id").needed();
const QUANTIZE: Param = Param::new("quantize", Kind::Choice(|| crate::launch::Quantize::ALL.into_iter().map(|q| q.key()).collect()), "What launched clips wait for").needed();

pub static LAUNCHER: Tool<Run> = Tool {
    name: "launcher",
    title: "Clip Launcher",
    about: "Fills the Clip Launcher's slots from the clip bank, and plays them. A column is a track. get_song launcher tells what is in it.",
    open: false,
    actions: &[
        changes("launch", "plays a slot's clip from the next beat it waits for, and gives that beat; a group's plays its tracks'", &[super::TRACK, ROW, TOGGLE], Run::Says("launch {#track} {row} {toggle=toggle}", Gives::Number("beat"))),
        changes("launch_row", "plays every clip in a row, and gives how many", &[ROW], Run::Says("launch-row {row}", Gives::Number("launched"))),
        changes("stop", "stops the clip of a track", &[TRACK], Run::Says("launcher-stop {#track}", Gives::Nothing)),
        changes("stop_all", "stops every clip", &[], Run::Says("launcher-stop all", Gives::Nothing)),
        changes("fill", "puts a clip of the bank in a slot; gives the clip's id", &[TRACK, ROW, ENTRY], Run::Says("launcher-set {#track} {row} {entry}", Gives::Number("clip"))),
        changes("clear", "empties a slot", &[TRACK, ROW], Run::Says("launcher-clear {#track} {row}", Gives::Nothing)),
        changes("move", "moves or copies a slot's clip to another slot", &[TRACK, ROW, TO_TRACK, TO_ROW, COPY], Run::Says("launcher-move {#track} {row} {#to_track} {to_row} {copy=copy}", Gives::Number("clip"))),
        changes("add_row", "adds a row at the end; gives how many there are", &[], Run::Says("launcher-rows add", Gives::Number("rows"))),
        changes("remove_row", "takes the last row away, if it is empty", &[], Run::Says("launcher-rows remove", Gives::Number("rows"))),
        changes("fold", "folds a group's column over those of its tracks, or opens it", &[GROUP, ON.needed()], Run::Says("launcher-fold {#track} {on}", Gives::Flag("on"))),
        changes("keys", "whether the computer's keys launch", &[ON.needed()], Run::Says("launcher-keys {on}", Gives::Flag("on"))),
        changes("quantize", "sets what launched clips wait for", &[QUANTIZE], Run::Says("launcher-quantize {quantize}", Gives::Text("quantize"))),
    ],
};

const PITCH: Param = Param::new("pitch", Kind::count(0, 127), "A MIDI note: 60 is C4").needed();
const VELOCITY: Param = Param::new("velocity", Kind::count(1, 127), "How hard it is struck; 100 without it");
const CONTROLLER: Param = Param::new("controller", Kind::count(0, 127), "Which controller").needed();
const VALUE: Param = Param::new("value", Kind::count(0, 127), "What it goes to").needed();
const BEND: Param = Param::new("bend", Kind::count(0, 16383), "How far: 8192 is not at all").needed();
const BYTES: Param = Param::new("bytes", Kind::List(&Kind::Text), "The message's bytes in hexadecimal, as 90").needed();
const NAME: Param = Param::new("name", Kind::Text, "What the device is called, or part of it").needed();

pub static MIDI: Tool<Run> = Tool {
    name: "midi",
    title: "MIDI input",
    about: "Plays the selected track as a keyboard would, and says which MIDI devices mms listens to.",
    open: false,
    actions: &[
        changes("note_on", "strikes a note, which sounds until note_off", &[PITCH, VELOCITY], Run::Says("midi-send on {pitch} {velocity}", Gives::Nothing)),
        changes("note_off", "lets a note go", &[PITCH], Run::Says("midi-send off {pitch}", Gives::Nothing)),
        changes("control", "moves a controller", &[CONTROLLER, VALUE], Run::Says("midi-send cc {controller} {value}", Gives::Nothing)),
        changes("bend", "moves the pitch wheel", &[BEND], Run::Says("midi-send bend {bend}", Gives::Nothing)),
        changes("raw", "sends a whole message", &[BYTES], Run::Says("midi-send raw {bytes}", Gives::Nothing)),
        changes("listen", "listens to a MIDI device or not; gives its name", &[NAME, ON.needed()], Run::Says("midi-input {name} {on}", Gives::Text("name"))),
        changes("mpe", "takes each note's own expression from its channel (MPE)", &[ON.needed()], Run::Says("mpe {on}", Gives::Flag("on"))),
        changes("computer_keyboard", "plays notes with the computer's keyboard", &[ON.needed()], Run::Says("keyboard-midi {on}", Gives::Text("keyboard"))),
    ],
};

const CLOSE: Param = Param::new("close", Kind::Flag, "Closes the preview too");

pub static PREVIEW: Tool<Run> = Tool {
    name: "preview_file",
    title: "Listen to a file",
    about: "Plays a sound or video file from the browser, as clicking it there does, without adding it to the project.",
    open: false,
    actions: &[
        changes("start", "shows the file and plays it, unless that is off in the settings", &[PATH], Run::Says("preview-file {path}", Gives::Nothing)),
        changes("stop", "stops it", &[CLOSE], Run::Says("preview-stop {close=close}", Gives::Nothing)),
        reads("status", "how it goes, and the tempo found in it", &[], Run::Says("preview-info", Gives::Text("preview"))),
    ],
};
