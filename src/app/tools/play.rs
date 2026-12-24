//! Playing: the transport, the Clip Launcher, MIDI and listening to a file.

use serde_json::json;

use super::{App, BEAT, Did, ON, PATH, Run, TRACK, changes, done, reads, round, told};
use crate::audio::LiveEvent;
use crate::launch::Quantize;
use crate::mcp::tool::{Args, Kind, Param, Tool};
use crate::model::Uid;

const LOOP_START: Param = Param::new("start", Kind::from_zero("beats"), "Where the loop starts; as it is without it and end");
const LOOP_END: Param = Param::new("end", Kind::from_zero("beats"), "Where the loop ends");

pub static TRANSPORT: Tool<Run> = Tool {
    name: "transport",
    title: "Play and record",
    about: "Plays, stops and records the song.",
    open: false,
    actions: &[
        changes("play", "plays on from the playhead", &[], |app, _, _| {
            if !app.session.transport.playing {
                app.session.transport.play();
            }
            done()
        }),
        changes("pause", "pauses, the playhead staying where it is", &[], |app, _, _| {
            if app.session.transport.playing {
                app.session.transport.pause();
            }
            done()
        }),
        changes("stop", "stops, and goes back to where it was played from; when it was stopped already, to the start", &[], |app, _, _| {
            app.session.transport.stop();
            done()
        }),
        changes("seek", "moves the playhead", &[BEAT], |app, _, args| {
            app.session.transport.seek(args.need("beat")?);
            done()
        }),
        changes("loop", "turns the loop on or off", &[ON.needed(), LOOP_START, LOOP_END], |app, _, args| {
            match (args.get("start"), args.get("end")) {
                (Some(start), Some(end)) if end > start => app.project.loop_range = (start, end),
                (None, None) => {}
                _ => return Err("a loop needs both a start and an end after it".into()),
            }
            app.session.transport.looping = args.on("on");
            done()
        }),
        changes("record", "starts or stops recording: MIDI into the selected track, and each armed track with an input into an audio clip", &[ON.needed()], |app, _, args| {
            if args.on("on") != app.session.transport.recording {
                app.session.transport.toggle_record();
            }
            done()
        }),
    ],
};

const ROW: Param = Param::new("row", Kind::INDEX, "A row of slots, from 0").needed();
const ENTRY: Param = Param::new("entry", Kind::Id, "A clip in the clip bank, by its id there (get_song bank)").needed();
const TO_TRACK: Param = Param::new("to_track", Kind::Id, "The track it goes to, by its id").needed();
const TO_ROW: Param = Param::new("to_row", Kind::INDEX, "The row it goes to").needed();
const COPY: Param = Param::new("copy", Kind::Flag, "Leaves it where it is too");
const TOGGLE: Param = Param::new("toggle", Kind::Flag, "Stops it if it plays");
const GROUP: Param = Param::new("track", Kind::Id, "A group's id").needed();
const QUANTIZE: Param = Param::new("quantize", Kind::Choice(|| Quantize::ALL.into_iter().map(|q| q.key()).collect()), "What launched clips wait for").needed();

pub static LAUNCHER: Tool<Run> = Tool {
    name: "launcher",
    title: "Clip Launcher",
    about: "Fills the Clip Launcher's slots from the clip bank, and plays them. A column is a track. get_song launcher tells what is in it.",
    open: false,
    actions: &[
        changes("launch", "plays a slot's clip from the next beat it waits for, and gives that beat; a group's plays its tracks'", &[TRACK, ROW, TOGGLE], |app, _, args| {
            let (track, row) = slot(app, args, "track", "row")?;
            let launch = &mut app.session.launch;
            let act = if args.on("toggle") { crate::launch::Launch::toggle } else { crate::launch::Launch::launch };
            if !act(launch, &app.project, &mut app.session.transport, track, row) {
                return Err(EMPTY.into());
            }
            let at = launch.queued.iter().rev().find(|q| q.row.is_none_or(|r| r == row)).map_or(0.0, |q| q.at);
            Ok(json!({ "beat": at }).into())
        }),
        changes("launch_row", "plays every clip in a row, and gives how many", &[ROW], |app, _, args| {
            match app.session.launch.launch_row(&app.project, &mut app.session.transport, args.need("row")?) {
                0 => Err("the row is empty".into()),
                launched => Ok(json!({ "launched": launched }).into()),
            }
        }),
        changes("stop", "stops the clip of a track", &[TRACK], |app, _, args| {
            let track = app.project.tracks[app.track_at(args, "track")?].id;
            app.session.launch.stop(&app.project, &app.session.transport, track);
            done()
        }),
        changes("stop_all", "stops every clip", &[], |app, _, _| {
            app.session.launch.stop_all(&app.project, &app.session.transport);
            done()
        }),
        changes("fill", "puts a clip of the bank in a slot; gives the clip's id", &[TRACK, ROW, ENTRY], |app, _, args| {
            let (track, row) = slot(app, args, "track", "row")?;
            let entry: Uid = args.need("entry")?;
            app.project.bank_entry(entry).ok_or_else(|| format!("no clip {} in the bank (get_song bank lists them)", entry.0))?;
            let id = app.project.fill_slot(track, row, entry).ok_or("a group's column holds no clips")?;
            app.step("Fill Slot");
            Ok(json!({ "clip": id.0 }).into())
        }),
        changes("clear", "empties a slot", &[TRACK, ROW], |app, _, args| {
            let (track, row) = slot(app, args, "track", "row")?;
            if !app.project.clear_slot(track, row) {
                return Err(EMPTY.into());
            }
            app.did("Clear Slot")
        }),
        changes("move", "moves or copies a slot's clip to another slot; gives its id there", &[TRACK, ROW, TO_TRACK, TO_ROW, COPY], |app, _, args| {
            let (from, to, copy) = (slot(app, args, "track", "row")?, slot(app, args, "to_track", "to_row")?, args.on("copy"));
            let id = app.project.move_slot(from, to, copy).ok_or("nothing to move there: an empty slot, the same one, or a group's")?;
            app.step(if copy { "Copy Slot" } else { "Move Slot" });
            Ok(json!({ "clip": id.0 }).into())
        }),
        changes("add_row", "adds a row at the end; gives how many there are", &[], |app, _, _| {
            app.project.add_launcher_row();
            app.step("Add Launcher Row");
            rows(app)
        }),
        changes("remove_row", "takes the last row away, if it is empty; gives how many there are", &[], |app, _, _| {
            if !app.project.remove_launcher_row() {
                return Err("the last row stays: one empty row below the last clip, and eight at least".into());
            }
            app.step("Remove Launcher Row");
            rows(app)
        }),
        changes("fold", "folds a group's column over those of its tracks, or opens it", &[GROUP, ON.needed()], |app, _, args| {
            let group = app.group_at(args)?;
            let folded = &mut app.session.launcher_folded;
            if args.on("on") { folded.insert(group) } else { folded.remove(&group) };
            done()
        }),
        changes("keys", "whether the computer's keys launch", &[ON.needed()], |app, _, args| {
            app.session.launch.keys = args.on("on");
            done()
        }),
        changes("quantize", "sets what launched clips wait for", &[QUANTIZE], |app, _, args| {
            app.session.launch.quantize = Quantize::from_key(&args.need::<String>("quantize")?).ok_or("no such time")?;
            done()
        }),
    ],
};

const EMPTY: &str = "the slot is empty";

/// The track and the row of a slot.
fn slot(app: &App, args: &Args, track: &str, row: &str) -> Result<(Uid, usize), String> {
    Ok((app.project.tracks[app.track_at(args, track)?].id, args.need(row)?))
}

fn rows(app: &App) -> Did {
    Ok(json!({ "rows": app.project.launcher_rows() }).into())
}

const PITCH: Param = Param::new("pitch", Kind::count(0, 127), "A MIDI note: 60 is C3").needed();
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
        changes("note_on", "strikes a note, which sounds until note_off", &[PITCH, VELOCITY], |app, _, args| {
            let velocity = args.get::<f32>("velocity").unwrap_or(100.0) / 127.0;
            play(app, LiveEvent::Note { channel: 0, pitch: args.need("pitch")?, velocity })
        }),
        changes("note_off", "lets a note go", &[PITCH], |app, _, args| play(app, LiveEvent::Note { channel: 0, pitch: args.need("pitch")?, velocity: 0.0 })),
        changes("control", "moves a controller", &[CONTROLLER, VALUE], |app, _, args| {
            play(app, LiveEvent::Control { channel: 0, controller: args.need("controller")?, value: args.need("value")? })
        }),
        changes("bend", "moves the pitch wheel", &[BEND], |app, _, args| play(app, LiveEvent::Bend { channel: 0, value: args.need("bend")? })),
        changes("raw", "sends a whole message", &[BYTES], |app, _, args| {
            let bytes: Vec<String> = args.need("bytes")?;
            let bytes: Vec<u8> = bytes.iter().map(|b| u8::from_str_radix(b.trim_start_matches("0x"), 16)).collect::<Result<_, _>>().map_err(|_| "`bytes` are hexadecimal, as 90")?;
            play(app, LiveEvent::parse(&bytes).ok_or("mms has no use for that message")?)
        }),
        changes("listen", "listens to a MIDI device or not; gives its name", &[NAME, ON.needed()], |app, _, args| {
            let name: String = args.need("name")?;
            let port = app.midi.ports.iter().find(|p| p.name.contains(&name)).map(|p| p.name.clone()).ok_or_else(|| format!("no MIDI device is called {name} (get_library midi_inputs lists them)"))?;
            app.midi.set_enabled(&port, args.on("on"));
            Ok(json!({ "name": port }).into())
        }),
        changes("mpe", "takes each note's own expression from its channel (MPE)", &[ON.needed()], |app, _, args| {
            app.midi.set_mpe(args.on("on"));
            done()
        }),
        changes("computer_keyboard", "plays notes with the computer's keyboard", &[ON.needed()], |app, _, args| {
            app.session.keys.on = args.on("on");
            done()
        }),
    ],
};

fn play(app: &mut App, event: LiveEvent) -> Did {
    if app.midi.send(event) { done() } else { Err("there is no sound output running".into()) }
}

const CLOSE: Param = Param::new("close", Kind::Flag, "Closes the preview too");

pub static PREVIEW: Tool<Run> = Tool {
    name: "preview_file",
    title: "Listen to a file",
    about: "Plays a sound or video file from the browser, as clicking it there does, without adding it to the project.",
    open: false,
    actions: &[
        changes("start", "shows the file and plays it, unless that is off in the settings", &[PATH], |app, _, args| {
            let path: std::path::PathBuf = args.need("path")?;
            let mut preview = crate::session::FilePreview::new(path.clone());
            if crate::config::settings().preview_autoplay {
                app.session.preview_command = Some(preview.play());
            }
            app.session.preview_file = Some(preview);
            app.browser.selected = Some(path);
            done()
        }),
        changes("stop", "stops it", &[CLOSE], |app, _, args| {
            if let Some(preview) = &mut app.session.preview_file {
                app.session.preview_command = Some(preview.pause());
            }
            if args.on("close") {
                app.session.preview_file = None;
            }
            done()
        }),
        reads("status", "how it goes, and the tempo found in it", &[], |app, _, _| {
            let p = app.session.preview_file.as_ref().ok_or("no file is being listened to")?;
            let take = p.take.map(|t| json!({ "tempo": t.found.map(round), "speed": round(t.speed), "beats": round(t.beats) }));
            Ok(told(json!({ "path": p.path, "playing": p.playing, "at": p.at.map(round), "as_found": take, "analysing": p.take.is_none() })).into())
        }),
    ],
};
