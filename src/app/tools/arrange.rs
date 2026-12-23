//! Arranging: the song, its tracks and clips, and their automation.

use serde_json::Value;

use super::{App, BEAT, CLIP, CLIPS as CLIP_IDS, END, Gives, LANE_TRACK, LENGTH, ON, PARAM, PATH, Reply, Run, START, TARGET, TARGET_DEVICE, TARGET_RETURN, TRACK, TRACKS as TRACK_IDS, changes};
use crate::mcp::tool::{Args, Kind, Param, Tool};
use crate::model::{AutomationShape, ScaleKind};

const BPM: Param = Param::new("bpm", Kind::Number { least: 20.0, most: 400.0, unit: "beats per minute" }, "The tempo").needed();
const AT: Param = Param { needed: false, about: "Where in the song: the section there; without it, at the playhead", ..BEAT };
const BEATS_PER_BAR: Param = Param::new("beats_per_bar", Kind::count(1, 16), "The time signature: so many quarter notes to a bar").needed();
const SWING: Param = Param::new("percent", Kind::Number { least: 0.0, most: 100.0, unit: "percent" }, "How late every second note comes").needed();
const SWING_OF: Param = Param::new("of", Kind::Choice(|| vec!["1/4", "1/8", "1/16", "1/32"]), "Which notes swing");
const ROOT: Param = Param::new("root", Kind::Choice(|| crate::model::NOTE_NAMES.to_vec()), "The note the scale starts from; without it there is no scale");
const SCALE: Param = Param::new("scale", Kind::Choice(|| ScaleKind::ALL.into_iter().map(|s| s.key()).collect()), "Which scale, with root");
const TO: Param = Param::new("to", Kind::from_zero("beats"), "Where it goes").needed();

pub static SONG: Tool<Run> = Tool {
    name: "song",
    title: "The song",
    about: "Sets what goes for the whole song or a section of it: tempo, time signature, swing and scale.",
    open: false,
    actions: &[
        changes("tempo", "sets the tempo", &[BPM], Run::Says("tempo {bpm}", Gives::Nothing)),
        changes("time_signature", "sets a section's time signature", &[BEATS_PER_BAR, AT], Run::Does(meter)),
        changes("swing", "sets how a section swings", &[SWING, SWING_OF, AT], Run::Does(meter)),
        changes("scale", "sets a section's scale, or none", &[ROOT, SCALE, AT], Run::Does(meter)),
        changes("add_section", "starts a section there; gives where, on the start of a bar", &[BEAT], Run::Says("section-add {beat}", Gives::Number("start"))),
        changes("remove_section", "joins the section that starts there to the one before", &[START], Run::Says("section-remove {start}", Gives::Nothing)),
        changes("move_section", "has the section that starts there start elsewhere", &[START, TO], Run::Says("section-move {start} {to}", Gives::Nothing)),
    ],
};

/// The time signature, swing or scale of the section at `beat`.
fn meter(app: &mut App, ctx: &eframe::egui::Context, args: &Args) -> Result<Reply, String> {
    let mut words = vec!["section-set".to_string(), args.get("beat").unwrap_or(app.session.transport.playhead).to_string()];
    if let Some(beats) = args.raw("beats_per_bar") {
        words.extend(["time-signature".to_string(), beats.to_string()]);
    } else if let Some(percent) = args.raw("percent") {
        words.extend(["swing".to_string(), percent.to_string()]);
        words.extend(args.get::<String>("of"));
    } else {
        words.push("scale".into());
        match (args.get::<String>("root"), args.get::<String>("scale")) {
            (Some(root), Some(scale)) => words.extend([root, scale]),
            (None, None) => words.push("none".into()),
            _ => return Err("a scale needs both its root and which it is".into()),
        }
    }
    app.say(ctx, &words, Gives::Nothing)
}

const TRACK_NAME: Param = Param::new("name", Kind::Text, "What the track is called");
const GROUP: Param = Param::new("group", Kind::Id, "The group it goes into, by its id; without it, out of its group");
const INPUT: Param = Param::new("input", Kind::Text, "What it records: none, a channel of the input device from 1, two side by side as 1+2, system for what the computer plays (get_library audio_inputs), or what another track or a device on it plays, by its key (get_library audio_sources)").needed();
const MONITOR: Param = Param::new("monitor", Kind::Choice(|| crate::model::Monitor::ALL.into_iter().map(|m| m.key()).collect()), "When its input is heard: auto is while it is armed, unless the song plays without recording").needed();
const RETURN: Param = Param::new("return", Kind::Id, "A return's id").needed();
const SENT: Param = Param::new("amount", Kind::Number { least: -60.0, most: 6.0, unit: "dB" }, "How much of it goes there: -60 is off");
const TAKEN: Param = Param::new("taken", Kind::Choice(|| vec!["pre", "post"]), "Before the track's fader (pre) or after it (post)");
const OWN: Param = Param::new("own", Kind::Flag, "In a process of its own").needed();

pub static TRACKS: Tool<Run> = Tool {
    name: "tracks",
    title: "Tracks",
    about: "Makes, groups and sets up tracks, and what they send to returns: tracks that play that through audio effects of their own, so that many share one reverb. get_state tells how they are.",
    open: false,
    actions: &[
        changes("add", "adds an empty track after the others, and selects it; gives its id", &[TRACK_NAME], Run::Says("add-track {name}", Gives::Track("track"))),
        changes("add_return", "adds a return, and selects it; gives its id", &[TRACK_NAME], Run::Says("add-return {name}", Gives::Track("track"))),
        changes("remove", "removes a track, a group (what is in it stays) or a return with all that is sent to it", &[TRACK], Run::Says("remove-track {#track}", Gives::Nothing)),
        changes("send", "sets how much of a track goes to a return, and from where; gives what it is then", &[TRACK, RETURN, SENT, TAKEN], Run::Says("send {#track} {#return} {amount} {taken}", Gives::Text("send"))),
        changes("duplicate", "copies tracks with all that is on them; gives the copies' ids", &[TRACK_IDS], Run::Says("duplicate-track {#tracks}", Gives::Tracks("tracks"))),
        changes("select", "selects a track: the device panel shows its devices, and MIDI goes to it", &[TRACK], Run::Says("select {#track}", Gives::Nothing)),
        changes("group", "puts tracks in a new group; gives its id", &[TRACK_IDS], Run::Says("group {#tracks}", Gives::Number("group"))),
        changes("ungroup", "takes a group away, its tracks staying", &[TRACK], Run::Says("ungroup {#track}", Gives::Nothing)),
        changes("move_to_group", "moves a track into a group or out of it", &[TRACK, GROUP], Run::Says("move-to-group {#track} {#group}", Gives::Nothing)),
        changes("collapse", "hides a group's tracks in the arrangement, or shows them", &[TRACK, ON.needed()], Run::Says("collapse {#track} {on}", Gives::Nothing)),
        changes("arm", "arms a track, for its input to be recorded", &[TRACK, ON.needed()], Run::Says("track-arm {#track} {on}", Gives::Nothing)),
        changes("input", "sets what a track records and, as its monitor says, lets through", &[TRACK, INPUT], Run::Says("track-input {#track} {input}", Gives::Text("input"))),
        changes("monitor", "sets when a track's input is heard", &[TRACK, MONITOR], Run::Says("track-monitor {#track} {monitor}", Gives::Text("monitor"))),
        changes("invert", "turns the phase of what comes out of a track", &[TRACK, ON.needed()], Run::Says("track-invert {#track} {on}", Gives::Nothing)),
        changes("own_process", "runs a track's plugins in a process of their own, so that one that crashes takes nothing with it", &[TRACK, OWN], Run::Does(own_process)),
    ],
};

fn own_process(app: &mut App, ctx: &eframe::egui::Context, args: &Args) -> Result<Reply, String> {
    let track = app.track_word(args.raw("track").unwrap_or(&Value::Null), false)?;
    app.say(ctx, &["track-process".into(), track, if args.on("own") { "own" } else { "shared" }.into()], Gives::Nothing)
}

const KIND: Param = Param::new("kind", Kind::Choice(|| vec!["midi", "audio", "video", "animation"]), "What it holds").needed();
const FILE_TRACK: Param = Param::new("track", Kind::Id, "A track's id; without it, a new track");
const ENTRY: Param = Param::new("entry", Kind::Id, "A clip in the clip bank, by its id there (get_song bank)").needed();
const ENTRIES: Param = Param::new("entries", Kind::List(&Kind::Id), "Clips in the clip bank, by their ids there").needed();
const LOOP: Param = Param::new("range", Kind::Numbers(&["start", "end"]), "What of its content plays round and round, in beats of it; without it, no loop");
const TAKE: Param = Param::new("take", Kind::count(0, u32::MAX as i64), "Which take (get_clips takes): 0 is what is drawn, or the clip's own file").needed();
const IN_START: Param = Param::new("start", Kind::any("beats of the content"), "From where").needed();
const IN_END: Param = Param::new("end", Kind::any("beats of the content"), "To where").needed();

pub static CLIPS: Tool<Run> = Tool {
    name: "clips",
    title: "Clips",
    about: "Makes, opens, links and fills clips of the arrangement. get_clips tells of them.",
    open: false,
    actions: &[
        changes("add", "adds an empty clip to a track; gives its id", &[TRACK, KIND, START, LENGTH], Run::Says("add-clip {#track} {kind} {start} {length}", Gives::Number("clip"))),
        changes("import", "adds a media or MIDI file as a clip; gives its id", &[PATH, BEAT, FILE_TRACK], Run::Does(import)),
        changes("place", "adds a clip from the clip bank; gives its id", &[ENTRY, BEAT, FILE_TRACK], Run::Does(place)),
        changes("remove_from_bank", "takes clips out of the clip bank; gives how many", &[ENTRIES], Run::Says("bank-remove {entries}", Gives::Number("removed"))),
        changes("open", "shows a clip in the editor", &[CLIP], Run::Says("open-clip {clip}", Gives::Nothing)),
        changes("select", "selects clips and no others", &[CLIP_IDS], Run::Says("select-clips {clips}", Gives::Nothing)),
        changes("link", "makes clips of the same content one another's: what is changed in one changes in all; gives how many", &[CLIP_IDS], Run::Says("link-clips {clips}", Gives::Number("linked"))),
        changes("unlink", "gives clips a content of their own again", &[CLIP_IDS], Run::Says("unlink-clips {clips}", Gives::Number("unlinked"))),
        changes("link_identical", "links all clips of a track that are the same", &[TRACK], Run::Says("link-identical {#track}", Gives::Number("linked"))),
        changes("set_file", "has an audio or video clip play another file; gives its new length", &[CLIP, PATH], Run::Does(set_file)),
        changes("loop", "sets what of its content a clip repeats", &[CLIP, LOOP], Run::Does(clip_loop)),
        changes("choose_take", "has a part of a clip play one of its takes", &[CLIP, TAKE, IN_START, IN_END], Run::Says("comp {clip} {take} {start} {end}", Gives::Nothing)),
    ],
};

/// A command that puts something on a track, or on a new one if none is given.
fn on_track(app: &mut App, ctx: &eframe::egui::Context, args: &Args, command: &str, first: Option<String>, last: Option<String>) -> Result<Reply, String> {
    let track = args.raw("track").map_or(Ok("new".into()), |id| app.track_word(id, false))?;
    let words = std::iter::once(command.to_string()).chain(first).chain([track, args.need::<f64>("beat")?.to_string()]).chain(last);
    app.say(ctx, &words.collect::<Vec<_>>(), Gives::Number("clip"))
}

fn import(app: &mut App, ctx: &eframe::egui::Context, args: &Args) -> Result<Reply, String> {
    on_track(app, ctx, args, "import-file", None, Some(args.need("path")?))
}

fn place(app: &mut App, ctx: &eframe::egui::Context, args: &Args) -> Result<Reply, String> {
    on_track(app, ctx, args, "bank-place", Some(args.need::<u64>("entry")?.to_string()), None)
}

fn set_file(app: &mut App, ctx: &eframe::egui::Context, args: &Args) -> Result<Reply, String> {
    let words = app.words("set-media {clip} {path}", args)?;
    app.say(ctx, &words, Gives::Nothing)?;
    Ok(serde_json::json!({ "length": app.clip_at(args)?.length }).into())
}

fn clip_loop(app: &mut App, ctx: &eframe::egui::Context, args: &Args) -> Result<Reply, String> {
    let range = if args.raw("range").is_some() { "{range}" } else { "off" };
    let words = app.words(&format!("clip-loop {{clip}} {range}"), args)?;
    app.say(ctx, &words, Gives::Nothing)
}

const SLICED: Param = Param::new("sliced", Kind::Flag, "By cutting the clip into slices, which leaves what it is made of as it is. Without it, its notes or frames themselves change");
const AT_CONTENT: Param = Param::new("at", Kind::any("beats of the content"), "Where in the clip").needed();

pub static RANGE: Tool<Run> = Tool {
    name: "clip_range",
    title: "A time range in a clip",
    about: "Copies, cuts, pastes and duplicates a range of time inside one clip.",
    open: false,
    actions: &[
        changes("copy", "copies the range; gives how long it is", &[CLIP, IN_START, IN_END], Run::Says("clip-range {clip} copy {start} {end}", Gives::Number("length"))),
        changes("cut", "copies the range and leaves a gap", &[CLIP, IN_START, IN_END, SLICED], Run::Says("clip-range {clip} cut {start} {end} {sliced=sliced}", Gives::Number("length"))),
        changes("paste", "puts what was copied over what is there", &[CLIP, AT_CONTENT, SLICED], Run::Says("clip-range {clip} paste {at} {sliced=sliced}", Gives::Nothing)),
        changes("duplicate", "repeats the range right after itself", &[CLIP, IN_START, IN_END, SLICED], Run::Says("clip-range {clip} duplicate {start} {end} {sliced=sliced}", Gives::Nothing)),
    ],
};

const SLICE: Param = Param::new("slice", Kind::Id, "A slice's id (get_clips slices)").needed();
const SLICE_IDS: Param = Param::new("slices", Kind::List(&Kind::Id), "The ids of slices").needed();
const RIGHT: Param = Param::new("right", Kind::Id, "The id of the slice after it").needed();
const EDGE: Param = Param::new("edge", Kind::Choice(|| vec!["start", "end"]), "Which end of it").needed();
const FADE: Param = Param::new("fade", Kind::Choice(|| vec!["in", "out"]), "Which of its fades").needed();
const SOURCE: Param = Param::new("source", Kind::any(""), "Where in the original it starts: in seconds of a file, in beats of notes and drawings").needed();

pub static SLICES: Tool<Run> = Tool {
    name: "clip_slices",
    title: "Slices of a clip",
    about: "Cuts a clip's content into slices and arranges them. Times are in beats of the content.",
    open: false,
    actions: &[
        changes("cut", "cuts there", &[CLIP, AT_CONTENT], Run::Says("clip-slice {clip} cut {at}", Gives::Nothing)),
        changes("remove", "takes a slice away", &[CLIP, SLICE], Run::Says("clip-slice {clip} remove {slice}", Gives::Nothing)),
        changes("move", "moves a slice to start there", &[CLIP, SLICE, AT_CONTENT], Run::Says("clip-slice {clip} move {slice} {at}", Gives::Nothing)),
        changes("duplicate", "copies a slice to start there", &[CLIP, SLICE, AT_CONTENT], Run::Says("clip-slice {clip} duplicate {slice} {at}", Gives::Nothing)),
        changes("trim", "moves one end of a slice there", &[CLIP, SLICE, EDGE, AT_CONTENT], Run::Says("clip-slice {clip} trim {slice} {edge} {at}", Gives::Nothing)),
        changes("meet", "moves the line between two slices that touch", &[CLIP, SLICE, RIGHT, AT_CONTENT], Run::Says("clip-slice {clip} meet {slice} {right} {at}", Gives::Nothing)),
        changes("slip", "has a slice play from elsewhere in the original, staying where it is", &[CLIP, SLICE, SOURCE], Run::Says("clip-slice {clip} slip {slice} {source}", Gives::Nothing)),
        changes("reverse", "plays a slice backwards, or forwards again", &[CLIP, SLICE], Run::Says("clip-slice {clip} reverse {slice}", Gives::Nothing)),
        changes("reverse_range", "plays a range of the clip backwards", &[CLIP, IN_START, IN_END], Run::Says("clip-slice {clip} reverse-range {start} {end}", Gives::Nothing)),
        changes("crossfade", "fades a slice into the one after it", &[CLIP, SLICE, RIGHT, LENGTH], Run::Says("clip-slice {clip} crossfade {slice} {right} {length}", Gives::Nothing)),
        changes("fade", "sets how long a slice fades in or out", &[CLIP, SLICE, FADE, LENGTH], Run::Says("clip-slice {clip} fade {slice} {fade} {length}", Gives::Nothing)),
        changes("join", "makes slices one; gives its id", &[CLIP, SLICE_IDS], Run::Says("clip-slice {clip} join {slices}", Gives::Number("slice"))),
        changes("link", "has slices play the same part of the original as `slice`", &[CLIP, SLICE, SLICE_IDS], Run::Says("clip-slice {clip} link {slice} {slices}", Gives::Nothing)),
        changes("unlink", "gives slices a part of their own", &[CLIP, SLICE_IDS], Run::Says("clip-slice {clip} unlink {slices}", Gives::Nothing)),
        changes("copy", "copies slices, to paste in this clip or another; gives how many", &[CLIP, SLICE_IDS], Run::Says("clip-slice {clip} copy {slices}", Gives::Number("copied"))),
        changes("paste", "puts the copied slices there", &[CLIP, AT_CONTENT], Run::Says("clip-slice {clip} paste {at}", Gives::Nothing)),
        changes("clear", "makes the clip whole again", &[CLIP], Run::Says("clip-slice {clip} clear", Gives::Nothing)),
    ],
};

const STRETCH: Param = Param::new("mode", Kind::Choice(|| crate::model::StretchMode::ALL.into_iter().map(|m| m.key()).collect()), "How its sound is stretched: beats keeps hits, tonal keeps chords, repitch is as tape does it").needed();
const FILE_TEMPO: Param = Param::new("bpm", Kind::Number { least: 1.0, most: 1000.0, unit: "beats per minute" }, "The tempo its file is in");
const FOUND: Param = Param::new("found", Kind::Flag, "Instead of bpm: the tempo found in the file");
const PICTURE: Param = Param::new("picture", Kind::Choice(|| crate::model::PictureMode::ALL.into_iter().map(|m| m.key()).collect()), "What a slowed video shows between two frames: the last, a blend, or what moved").needed();
const STRENGTH: Param = Param::new("strength", Kind::within(0.0, 1.0), "How far the hits go to the grid; all the way without it");
const MARKER: Param = Param::new("marker", Kind::Id, "A stretch marker's id (get_clips markers)").needed();

pub static TIMING: Tool<Run> = Tool {
    name: "clip_timing",
    title: "Timing and stretching",
    about: "Stretches audio, video and animation clips and puts their beats where they belong.",
    open: false,
    actions: &[
        changes("mode", "sets how a clip's sound is stretched", &[CLIP, STRETCH], Run::Says("stretch {clip} {mode}", Gives::Nothing)),
        changes("tempo", "stretches the whole file to the song from the tempo it is in; without either, not at all", &[CLIP, FILE_TEMPO, FOUND], Run::Does(tempo)),
        changes("length", "stretches a clip from its start to that length", &[CLIP, LENGTH], Run::Says("stretch-clip {clip} {length}", Gives::Nothing)),
        changes("picture", "sets what a slowed video clip shows between two frames", &[CLIP, PICTURE], Run::Says("picture {clip} {picture}", Gives::Nothing)),
        changes("quantize", "moves the hits of an audio clip to the grid that is set", &[CLIP, STRENGTH], Run::Says("quantize {clip} {strength}", Gives::Text("made"))),
        changes("warp_to_grid", "puts the beats found in its file on the song's", &[CLIP], Run::Says("warp-grid {clip}", Gives::Text("tempo"))),
        changes("add_marker", "puts a stretch marker there; gives its id", &[CLIP, AT_CONTENT], Run::Says("marker-add {clip} {at}", Gives::Number("marker"))),
        changes("move_marker", "moves what a stretch marker holds there", &[CLIP, MARKER, AT_CONTENT], Run::Says("marker-move {clip} {marker} {at}", Gives::Nothing)),
        changes("remove_marker", "takes a stretch marker away", &[CLIP, MARKER], Run::Says("marker-remove {clip} {marker}", Gives::Nothing)),
    ],
};

fn tempo(app: &mut App, ctx: &eframe::egui::Context, args: &Args) -> Result<Reply, String> {
    let tempo = match (args.raw("bpm"), args.on("found")) {
        (Some(_), true) => return Err("either bpm or found".into()),
        (Some(bpm), false) => bpm.to_string(),
        (None, true) => "song".into(),
        (None, false) => "off".into(),
    };
    let clip = args.need::<u64>("clip")?.to_string();
    app.say(ctx, &["clip-tempo".into(), clip, tempo], Gives::Text("file_tempo"))
}

const TIME_TRACKS: Param = Param { about: "The tracks it takes the clips of, by their ids", ..TRACK_IDS };
const LANES: Param = Param::new(
    "lanes",
    Kind::List(&Kind::Fields(&[LANE_TRACK, LANE])),
    "The automation lanes it takes the curves of",
)
.needed();
const LANE: Param = Param::new("lane", Kind::INDEX, "A lane's index in its track (get_song automation)").needed();
const PASTE_AT: Param = Param { needed: false, about: "Where; without it at the time selection, else the playhead", ..BEAT };
const TOOL: Param = Param::new("tool", Kind::Choice(|| crate::session::Tool::ALL.into_iter().map(|(t, _)| t.key()).collect()), "What the mouse does in the arrangement and the editors").needed();
const GRID: Param = Param::new("grid", Kind::Text, "Off, Auto, a note value from 1/1 to 1/32, with D for dotted or T for triplets (1/8T), finer or coarser").needed();
const STEP: Param = Param::new("step", Kind::INDEX, "A step of the history (get_song history); 0 is before the first").needed();

pub static EDIT: Tool<Run> = Tool {
    name: "edit",
    title: "Edit",
    about: "Selects time in the arrangement and works on it, as the Edit menu does, and goes back and forth in the undo history.",
    open: false,
    actions: &[
        changes("undo", "takes the last step back", &[], Run::Says("undo", Gives::Nothing)),
        changes("redo", "takes a step again that was taken back", &[], Run::Says("redo", Gives::Nothing)),
        changes("go_to_step", "has the project as it was after that step", &[STEP], Run::Says("history-jump {step}", Gives::Nothing)),
        changes("select_time", "selects a time on tracks", &[START, END, TIME_TRACKS], Run::Says("select-time {start} {end} {#tracks}", Gives::Nothing)),
        changes("select_lane_time", "selects a time on automation lanes", &[START, END, LANES], Run::Does(select_lanes)),
        changes("copy", "copies the selected time, clips or automation; tells what", &[], Run::Says("copy", Gives::Text("copied"))),
        changes("cut", "copies and deletes it", &[], Run::Says("cut", Gives::Text("copied"))),
        changes("paste", "puts what was copied in the arrangement", &[PASTE_AT], Run::Says("paste {beat}", Gives::Nothing)),
        changes("delete_time", "deletes what is in the selected time", &[], Run::Says("delete-time", Gives::Text("did"))),
        changes("duplicate_time", "repeats the selected time after itself", &[], Run::Says("duplicate-time", Gives::Text("did"))),
        changes("join", "makes the clips in the selected time one on each track; gives their ids", &[], Run::Says("join", Gives::Numbers("clips"))),
        changes("split", "splits clips at the ends of the selected time, else the selected clips at the playhead", &[], Run::Says("split", Gives::Text("did"))),
        changes("slice", "splits one clip there", &[CLIP, BEAT], Run::Says("slice {clip} {beat}", Gives::Text("did"))),
        changes("bounce", "renders the selected time or clips to a file, in their place; get_state tells when it is done", &[], Run::Says("bounce", Gives::Nothing)),
        changes("tool", "picks the mouse's tool", &[TOOL], Run::Says("tool {tool}", Gives::Nothing)),
        changes("grid", "sets the grid that edits snap to", &[GRID], Run::Says("snap {grid}", Gives::Nothing)),
    ],
};

fn select_lanes(app: &mut App, ctx: &eframe::egui::Context, args: &Args) -> Result<Reply, String> {
    let mut words = app.words("select-lane-time {start} {end}", args)?;
    for lane in args.need::<Vec<Value>>("lanes")? {
        words.extend([app.track_word(&lane["track"], true)?, lane["lane"].to_string()]);
    }
    app.say(ctx, &words, Gives::Nothing)
}

const POINT: Param = Param::new("point", Kind::INDEX, "A point's index in the lane").needed();
const VALUE: Param = Param::new("value", Kind::within(0.0, 1.0), "The value there, from the lowest to the highest");
/// What a point is changed to: what isn't given stays.
pub(super) const POINT_BEAT: Param = Param { needed: false, about: "Where the point goes", ..BEAT };
pub(super) const POINT_VALUE: Param = VALUE;
pub(super) const SHAPE: Param = Param::new("shape", Kind::Choice(|| AutomationShape::ALL.into_iter().map(|s| s.key()).collect()), "How it goes from this point to the next");
pub(super) const TENSION: Param = Param::new("tension", Kind::within(-1.0, 1.0), "How far that bends");
pub(super) const HANDLES: Param = Param::new("handles", Kind::Numbers(&["x1", "y1", "x2", "y2"]), "A bezier shape's two handles: x from 0 to 1 of the way to the next point, y a value");

pub static AUTOMATION: Tool<Run> = Tool {
    name: "automation",
    title: "Automation",
    about: "Draws how a track's volume, pan and device parameters change over the song. get_song automation tells the lanes and points.",
    open: false,
    actions: &[
        changes("add_lane", "gives a parameter a lane, or the one it has; gives its index", &[LANE_TRACK, TARGET, TARGET_RETURN, TARGET_DEVICE, PARAM], Run::Says("automation-lane {~track} {target}", Gives::Number("lane"))),
        changes("add_point", "adds a point; gives its index", &[LANE_TRACK, LANE, BEAT, VALUE.needed()], Run::Says("automation-point {~track} {lane} add {beat} {value}", Gives::Number("point"))),
        changes(
            "set_point",
            "changes what is given of a point",
            &[LANE_TRACK, LANE, POINT, POINT_BEAT, POINT_VALUE, SHAPE, TENSION, HANDLES],
            Run::Says("automation-point {~track} {lane} set {point} beat={beat} value={value} shape={shape} tension={tension} handles={handles}", Gives::Nothing),
        ),
        changes("remove_point", "takes a point away", &[LANE_TRACK, LANE, POINT], Run::Says("automation-point {~track} {lane} remove {point}", Gives::Nothing)),
        changes("show", "shows the automation in the arrangement, or hides it", &[ON.needed()], Run::Says("show-automation {on}", Gives::Nothing)),
        changes("open_lanes", "opens or closes the lanes of every track", &[ON.needed()], Run::Says("expand-automation {on}", Gives::Nothing)),
    ],
};
