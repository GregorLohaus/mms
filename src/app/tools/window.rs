//! The window: its layouts and panels, the settings, painting, and the mouse and keys for what no
//! other tool does.

use eframe::egui;
use serde_json::json;

use super::{App, BEAT, CLIP, FOLDER, Gives, ON, Reply, Run, changes, loses};
use crate::mcp::tool::{Args, Kind, Param, Tool};
use crate::ui::layout::{Dock, View};

const COLOR: Param = Param::new("color", Kind::Text, "A colour with how solid it is, as #rrggbbaa");
const SIZE: Param = Param::new("size", Kind::Number { least: 0.5, most: 300.0, unit: "pixels of a picture 1080 high" }, "How thick");
const TAPER: Param = Param::new("taper", Kind::within(0.0, 1.0), "How far a stroke thins out at its ends");
const POINTS: Param = Param::new("points", Kind::List(&Kind::Numbers(&["x", "y"])), "What the stroke goes through, from 0 to 1 of the picture's width and height").needed();
const ERASE: Param = Param::new("erase", Kind::Flag, "Takes away what is there");
const FRAME: Param = Param { about: "Where in the clip, in its content", ..BEAT };
const BRUSH_TOOL: Param = Param::new("tool", Kind::Choice(|| crate::session::PaintTool::ALL.into_iter().map(|t| t.key()).collect()), "What the mouse paints with");
const SMOOTHING: Param = Param::new("smoothing", Kind::within(0.0, 1.0), "How far strokes are smoothed");
const BACKDROP: Param = Param::new("backdrop", Kind::Choice(|| vec!["paper", "song"]), "What is behind the drawing while it is painted");
const SONG_OPACITY: Param = Param::new("song_opacity", Kind::within(0.0, 1.0), "How far the song's picture shows through");
/// By what the brush's settings are called, and what the socket calls them.
const BRUSH: &[Param] = &[BRUSH_TOOL, COLOR, SIZE, SMOOTHING, TAPER, BACKDROP, SONG_OPACITY];

pub static PAINT: Tool<Run> = Tool {
    name: "paint",
    title: "Paint",
    about: "Draws in animation clips, frame by frame. get_clips frames tells what frames there are.",
    open: false,
    actions: &[
        changes("stroke", "paints a stroke on the frame there, or on a new one", &[CLIP, FRAME, COLOR.needed(), SIZE.needed(), POINTS, TAPER, ERASE], Run::Does(stroke)),
        changes("delete_frame", "deletes the frame there", &[CLIP, FRAME], Run::Says("paint {clip} delete {beat}", Gives::Nothing)),
        changes("tween", "has the frame there turn into the next one bit by bit, or stay until then", &[CLIP, FRAME, ON.needed()], Run::Says("paint {clip} tween {beat} {on}", Gives::Nothing)),
        changes("brush", "sets what is given of the Paint panel's brush, for the user", BRUSH, Run::Does(|app, ctx, args| each(app, ctx, args, BRUSH, |name| format!("brush {} {{{name}}}", name.replace('_', "-"))))),
    ],
};

fn stroke(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    let mut words = app.words("paint {clip} stroke {beat} {color} {size} taper={taper} {erase=erase}", args)?;
    words.extend(args.need::<Vec<[f32; 2]>>("points")?.iter().map(|[x, y]| format!("{x},{y}")));
    app.say(ctx, &words, Gives::Nothing)
}

/// Runs a command for each of `params` that is given, `command` making it from the name.
fn each(app: &mut App, ctx: &egui::Context, args: &Args, params: &[Param], command: impl Fn(&str) -> String) -> Result<Reply, String> {
    let given: Vec<&str> = params.iter().map(|p| p.name).filter(|name| args.raw(name).is_some()).collect();
    if given.is_empty() {
        return Err("nothing to set was given".into());
    }
    for name in given {
        let words = app.words(&command(name), args)?;
        app.say(ctx, &words, Gives::Nothing).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(json!({ "done": true }).into())
}

const VIEW_NAME: Param = Param::new("view", Kind::Choice(views), "Which view").needed();
const LAYOUT: Param = Param::new("layout", Kind::Text, "A layout's name (get_library layouts)").needed();
const NEW_NAME: Param = Param::new("name", Kind::Text, "What it is called");
const PANEL: Param = Param::new("panel", Kind::Text, "A view (arranger, mixer, inspector, editor, devices, automation, paint, scope, meters, preview, browser, history, bank, launcher) or a tabbed panel's name").needed();
const DOCK: Param = Param::new("place", Kind::Choice(docks), "The side of the window, its middle, or a window of its own").needed();
const X: Param = Param::new("x", Kind::from_zero("points"), "With place window: how far from the left");
const Y: Param = Param::new("y", Kind::from_zero("points"), "With place window: how far from the top");
const SIDE: Param = Param::new("side", Kind::Choice(|| vec!["left", "right", "top", "bottom"]), "Which side").needed();
const PIXELS: Param = Param::new("size", Kind::Number { least: 0.0, most: 10000.0, unit: "points" }, "How wide or high it is").needed();
const SHARE: Param = Param::new("share", Kind::Number { least: 0.05, most: 100.0, unit: "" }, "How much of its side a panel has, against the 1 of others").needed();
const WIDTH: Param = Param::new("width", Kind::Number { least: 900.0, most: 10000.0, unit: "points" }, "How wide").needed();
const HEIGHT: Param = Param::new("height", Kind::Number { least: 560.0, most: 10000.0, unit: "points" }, "How high").needed();
const DIALOG: Param = Param::new("dialog", Kind::Choice(|| vec!["settings", "audio", "render", "multiplayer"]), "Which").needed();
const MESSAGE: Param = Param::new("message", Kind::Text, "What to write in it, for the user to send or not");
const EDITOR_AS: Param = Param::new("as", Kind::Choice(|| vec!["clip", "timeline"]), "The clip on its own, or where it is in the song").needed();

fn views() -> Vec<&'static str> {
    View::ALL.into_iter().map(View::key).collect()
}

fn docks() -> Vec<&'static str> {
    Dock::ALL.into_iter().map(Dock::key).collect()
}

pub static VIEW: Tool<Run> = Tool {
    name: "view",
    title: "What is shown",
    about: "Shows parts of mms to the user. get_library layouts tells what layouts and panels there are.",
    open: false,
    actions: &[
        changes("show", "brings a view in front", &[VIEW_NAME], Run::Says("tab {view}", Gives::Nothing)),
        changes("layout", "goes to a layout of the window", &[LAYOUT], Run::Says("view {layout}", Gives::Text("layout"))),
        changes("editor_as", "has the editor show a clip on its own or on the song's timeline", &[EDITOR_AS], Run::Says("clip-view {as}", Gives::Nothing)),
        changes("open_dialog", "opens a dialog", &[DIALOG], Run::Says("show-{dialog}", Gives::Nothing)),
        changes("close_dialog", "closes it", &[DIALOG], Run::Says("show-{dialog} off", Gives::Nothing)),
        changes("report_problem", "opens the box with which the user tells those who make mms what went wrong", &[MESSAGE], Run::Says("report {message}", Gives::Nothing)),
        changes("window_size", "sets how large the window is", &[WIDTH, HEIGHT], Run::Says("window-size {width} {height}", Gives::Nothing)),
        changes("probe", "plays a few seconds without a sound for the devices' pictures to show something, for screenshots where there is no audio device", &[], Run::Says("probes-offline", Gives::Nothing)),
    ],
};

const TABBED: Param = Param::new("name", Kind::Text, "A tabbed panel's name").needed();
const TAB_VIEWS: Param = Param::new("views", Kind::List(&Kind::Choice(views)), "The views in its tabs, in order").needed();
const RENAMED: Param = Param::new("new_name", Kind::Text, "What it is called from now on").needed();

pub static PANELS: Tool<Run> = Tool {
    name: "panels",
    title: "Layouts and panels",
    about: "Arranges the panels of the window. What changes is the layout that is on.",
    open: false,
    actions: &[
        changes("place", "puts a panel somewhere", &[PANEL, DOCK, X, Y], Run::Says("layout place {panel} {place} {x} {y}", Gives::Nothing)),
        changes("hide", "takes a panel away", &[PANEL], Run::Says("layout place {panel} off", Gives::Nothing)),
        changes("side_size", "sets how wide or high a side is", &[SIDE, PIXELS], Run::Says("layout size {side} {size}", Gives::Nothing)),
        changes("share", "sets how much of its side a panel has", &[PANEL, SHARE], Run::Says("layout share {panel} {share}", Gives::Nothing)),
        changes("add_layout", "copies the layout as a new one, and goes to it", &[NEW_NAME], Run::Says("layout add {name}", Gives::Nothing)),
        changes("rename_layout", "renames the layout", &[NEW_NAME.needed()], Run::Says("layout rename {name}", Gives::Nothing)),
        loses("remove_layout", "deletes a layout", &[LAYOUT], Run::Says("layout remove {layout}", Gives::Nothing)),
        changes("add_tabbed", "makes a panel that shows several views in tabs; gives its name. place puts it somewhere", &[TABBED, TAB_VIEWS], Run::Says("tabbed-panel add {name} {views}", Gives::Text("name"))),
        changes("set_tabs", "sets the views in a tabbed panel", &[TABBED, TAB_VIEWS], Run::Says("tabbed-panel tabs {name} {views}", Gives::Nothing)),
        changes("rename_tabbed", "renames a tabbed panel; gives its name", &[TABBED, RENAMED], Run::Says("tabbed-panel rename {name} {new_name}", Gives::Text("name"))),
        loses("remove_tabbed", "deletes a tabbed panel", &[TABBED], Run::Says("tabbed-panel remove {name}", Gives::Nothing)),
    ],
};

const METER_TRACK: Param = Param::new("track", Kind::Id, "What they measure: a track's id, or the master track's").needed();
const SECTION: Param = Param::new("section", Kind::Choice(|| crate::ui::meters::Section::ALL.into_iter().map(|s| s.key()).collect()), "A part of the Meters panel").needed();
const SCOPE_LENGTH: Param = Param::new("length", Kind::Choice(|| crate::ui::scope::LENGTHS.iter().map(|(name, _)| *name).collect()), "How long a stretch it shows");
const SCOPE_SHOW: Param = Param::new("show", Kind::Choice(|| vec!["sum", "layers", "both"]), "The sounds together, each on its own, or both");
const SCOPE_ZOOM: Param = Param::new("zoom", Kind::Choice(|| vec!["1", "2", "4", "8"]), "How many times larger");
const SCOPE: &[Param] = &[SCOPE_LENGTH, SCOPE_SHOW, SCOPE_ZOOM];

pub static METERS: Tool<Run> = Tool {
    name: "meters",
    title: "Meters and Scope",
    about: "Sets up the Meters and Scope panels. Place them first (panels place); get_song meters and scope tell what they read.",
    open: false,
    actions: &[
        changes("measure", "sets what the meters measure", &[METER_TRACK], Run::Says("meters source {~track}", Gives::Nothing)),
        changes("section", "shows a part of the Meters panel or hides it", &[SECTION, ON.needed()], Run::Says("meters section {section} {on}", Gives::Nothing)),
        changes("reset", "starts measuring loudness and peaks anew", &[], Run::Says("meters-reset", Gives::Nothing)),
        changes("scope", "sets what is given of the Scope panel", SCOPE, Run::Does(|app, ctx, args| each(app, ctx, args, SCOPE, |name| format!("scope {name} {{{name}}}")))),
    ],
};

/// By what the settings are called; the socket calls them the same with other dashes.
const SETTINGS_: &[Param] = &[
    Param::new("preview_autoplay", Kind::Flag, "Files picked in the browser play at once"),
    Param::new("preview_volume", Kind::Number { least: -60.0, most: 6.0, unit: "dB" }, "How loud they do"),
    Param::new("auto_stretch", Kind::Flag, "Loops are stretched to the song's tempo when they are added"),
    Param::new("audio_export", Kind::Choice(|| crate::model::AudioExport::ALL.into_iter().map(|a| a.key()).collect()), "What audio clips are exported as"),
    Param::new("video_quality", Kind::count(14, 35), "The CRF of exported video: lower is better and larger"),
    Param::new("device_params", Kind::Choice(|| crate::config::DeviceParams::ALL.into_iter().map(|d| d.key()).collect()), "How the device panel shows the parameters of mms's own devices"),
    Param::new("clip_opacity", Kind::Number { least: 0.0, most: 100.0, unit: "percent" }, "How solid clips are in the arrangement"),
    Param::new("oversampling", Kind::Choice(oversampling), "How much faster than the output distortion and synths run while playing"),
    Param::new("render_oversampling", Kind::Choice(oversampling), "The same for exports"),
    Param::new("name", Kind::Text, "What others in a session see the user as"),
    Param::new("relay", Kind::Text, "The address of a relay of the user's own for sessions; empty for public ones"),
    Param::new("audio_input", Kind::Text, "The device to record from by its name, or auto"),
    Param::new("metronome", Kind::Flag, "In this project: clicks while it plays"),
    Param::new("comping", Kind::Flag, "In this project: recording over a clip adds takes"),
    Param::new("count_in", Kind::count(0, 4), "In this project: how many bars are counted in before recording"),
    Param::new("input_quantize", Kind::Flag, "In this project: recorded notes go to the grid"),
    Param::new("render_format", Kind::Choice(super::files::formats), "In this project: what is exported"),
    Param::new("render_height", Kind::count(16, 8640), "In this project: how many pixels high exported video is"),
    Param::new("render_fps", Kind::count(1, 240), "In this project: how many frames a second it has"),
    Param::new("render_tail", Kind::Number { least: 0.0, most: 600.0, unit: "seconds" }, "In this project: how long exports go on after the end, for what rings on"),
];

fn oversampling() -> Vec<&'static str> {
    crate::config::Oversampling::ALL.into_iter().map(|o| o.key()).collect()
}

const THEME: Param = Param::new("theme", Kind::Text, "A theme's name (get_library themes)").needed();
const COLORS: Param = Param::new("colors", Kind::Choice(|| crate::ui::theme::WaveColors::ALL.into_iter().map(|w| w.key()).collect()), "What waveforms are coloured by").needed();
const ITEM: Param = Param::new("item", Kind::Choice(|| crate::ui::transport::BarItem::ALL.into_iter().map(|i| i.key()).collect()), "Something in the top bar").needed();
const SHORTCUT: Param = Param::new("shortcut", Kind::Text, "What the shortcut does, by its name there (get_library shortcuts)").needed();
const KEYS: Param = Param::new("keys", Kind::Text, "The keys, as get_library shortcuts writes them: Cmd+Shift+K").needed();

pub static SETTINGS: Tool<Run> = Tool {
    name: "settings",
    title: "Settings",
    about: "Changes mms's settings, which go for every project, and the few of the project. get_library settings tells how they are.",
    open: false,
    actions: &[
        changes("set", "sets what is given", SETTINGS_, Run::Does(|app, ctx, args| each(app, ctx, args, SETTINGS_, |name| format!("settings-set {} {{{name}}}", name.trim_start_matches("preview_").replace('_', "-"))))),
        changes("theme", "changes the colours; gives the theme's name", &[THEME], Run::Says("theme {theme}", Gives::Text("theme"))),
        changes("waveform_colors", "sets what waveforms are coloured by", &[COLORS], Run::Says("waveform-colors {colors}", Gives::Nothing)),
        changes("top_bar", "shows something in the top bar or hides it", &[ITEM, ON.needed()], Run::Says("top-bar {item} {on}", Gives::Nothing)),
        changes("add_folder", "adds a folder to the browser", &[FOLDER], Run::Says("settings-root add {path}", Gives::Nothing)),
        changes("remove_folder", "takes a folder out of the browser; the folder itself stays", &[FOLDER], Run::Says("settings-root remove {path}", Gives::Nothing)),
        changes("shortcut_hints", "shows the bars that tell the shortcuts, or hides them", &[ON.needed()], Run::Says("hints {on}", Gives::Flag("on"))),
        changes("set_shortcut", "gives something other keys; gives them as they are shown", &[SHORTCUT, KEYS], Run::Says("bind {shortcut} {keys}", Gives::Text("keys"))),
        changes("ask_shortcut", "has the next keys the user presses be a shortcut's", &[SHORTCUT], Run::Says("capture {shortcut}", Gives::Nothing)),
        changes("reset_shortcut", "gives a shortcut, or all without one, the keys they come with", &[Param { needed: false, ..SHORTCUT }], Run::Says("unbind-reset {shortcut}", Gives::Nothing)),
    ],
};

const AT_X: Param = Param::new("x", Kind::from_zero("points"), "From the left of the window").needed();
const AT_Y: Param = Param::new("y", Kind::from_zero("points"), "From its top").needed();
const TO_X: Param = Param::new("to_x", Kind::from_zero("points"), "Where it is dragged to").needed();
const TO_Y: Param = Param::new("to_y", Kind::from_zero("points"), "Where it is dragged to").needed();
const RIGHT: Param = Param::new("right", Kind::Flag, "With the right button");
const MIDDLE: Param = Param::new("middle", Kind::Flag, "With the middle button");
const DOUBLE: Param = Param::new("double", Kind::Flag, "Twice");
const HELD: Param = Param::new("held", Kind::List(&Kind::Choice(|| vec!["shift", "ctrl", "cmd", "alt"])), "Keys held down meanwhile");
const STEPS: Param = Param::new("steps", Kind::count(1, 500), "Over how many frames; 12 without it");
const DX: Param = Param::new("dx", Kind::any("points"), "How far to the right").needed();
const DY: Param = Param::new("dy", Kind::any("points"), "How far down the content moves").needed();
const KEY: Param = Param::new("key", Kind::Text, "A key: A, 1, Space, Enter, Escape, Delete, ArrowLeft, F1").needed();
const TEXT: Param = Param::new("text", Kind::Text, "What is typed").needed().secret();

pub static INPUT: Tool<Run> = Tool {
    name: "input",
    title: "Mouse and keys",
    about: "Works the window with the mouse and keys, for what no other tool does. Take a screenshot first: what is at x, y in it is at x, y here. Don't open what shows a system dialog (a file chooser): it stops mms until the user closes it.",
    open: false,
    actions: &[
        changes("move", "moves the pointer", &[AT_X, AT_Y], Run::Says("move {x} {y}", Gives::Nothing)),
        changes("click", "clicks", &[AT_X, AT_Y, RIGHT, DOUBLE, HELD], Run::Says("click {x} {y} {right=right} {double=double} {held}", Gives::Nothing)),
        changes("drag", "drags from there", &[AT_X, AT_Y, TO_X, TO_Y, STEPS, RIGHT, MIDDLE, HELD], Run::Says("drag {x} {y} {to_x} {to_y} {steps} {right=right} {middle=middle} {held}", Gives::Nothing)),
        changes("scroll", "scrolls there", &[AT_X, AT_Y, DX, DY, HELD], Run::Says("scroll {x} {y} {dx} {dy} {held}", Gives::Nothing)),
        loses("key", "presses a key, which does what its shortcut does", &[KEY, HELD], Run::Says("key {key} {held}", Gives::Nothing)),
        changes("type", "types text where the caret is", &[TEXT], Run::Says("type {text}", Gives::Nothing)),
    ],
};
