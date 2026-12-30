//! The window: its layouts and panels, the settings, painting, and the mouse and keys for what no
//! other tool does.

use std::path::PathBuf;

use eframe::egui::{self, Event, Modifiers, PointerButton};
use serde_json::json;

use super::{App, BEAT, CLIP, Did, FOLDER, ON, Reply, Run, changes, done, loses, something};
use crate::audio_data::Band;
use crate::config::{DeviceParams, DeviceSort, Oversampling};
use crate::mcp::tool::{Args, Kind, Param, Tool};
use crate::model::{AudioExport, ClipContent, Drawing, Stroke};
use crate::session::{Backdrop, ClipView, PaintTool};
use crate::ui::layout::{Dock, Panel, Request, TabbedPanel, View};
use crate::ui::meters::Section;
use crate::ui::scope;
use crate::ui::theme::WaveColors;
use crate::ui::transport::BarItem;

const COLOR: Param = Param::new("color", Kind::Text, "A colour with how solid it is, as #rrggbbaa");
const SIZE: Param = Param::new("size", Kind::Number { least: 0.5, most: 300.0, unit: "pixels of a picture 1080 high" }, "How thick");
const TAPER: Param = Param::new("taper", Kind::within(0.0, 1.0), "How far a stroke thins out at its ends");
const POINTS: Param = Param::new("points", Kind::List(&Kind::Numbers(&["x", "y"])), "What the stroke goes through, from 0 to 1 of the picture's width and height").needed();
const ERASE: Param = Param::new("erase", Kind::Flag, "Takes away what is there");
const FRAME: Param = Param { about: "Where in the clip, in its content", ..BEAT };
const BRUSH_TOOL: Param = Param::new("tool", Kind::Choice(|| PaintTool::ALL.into_iter().map(|t| t.key()).collect()), "What the mouse paints with");
const SMOOTHING: Param = Param::new("smoothing", Kind::within(0.0, 1.0), "How far strokes are smoothed");
const BACKDROP: Param = Param::new("backdrop", Kind::Choice(|| vec!["paper", "song"]), "What is behind the drawing while it is painted");
const SONG_OPACITY: Param = Param::new("song_opacity", Kind::within(0.0, 1.0), "How far the song's picture shows through");
const BRUSH: &[Param] = &[BRUSH_TOOL, COLOR, SIZE, SMOOTHING, TAPER, BACKDROP, SONG_OPACITY];

pub static PAINT: Tool<Run> = Tool {
    name: "paint",
    title: "Paint",
    about: "Draws in animation clips, frame by frame. get_clips frames tells what frames there are.",
    open: false,
    actions: &[
        changes("stroke", "paints a stroke on the frame there, or on a new one", &[CLIP, FRAME, COLOR.needed(), SIZE.needed(), POINTS, TAPER, ERASE], |app, _, args| {
            let mut stroke = Stroke::plain(color(args)?.ok_or("`color` is missing")?, args.need("size")?, args.need("points")?);
            stroke.taper = args.get("taper").unwrap_or(stroke.taper);
            stroke.erase = args.on("erase");
            drawing_mut(app, args)?.add_stroke(args.need("beat")?, stroke);
            app.did("Paint Stroke")
        }),
        changes("delete_frame", "deletes the frame there", &[CLIP, FRAME], |app, _, args| {
            drawing_mut(app, args)?.remove_frame(args.need("beat")?);
            app.did("Delete Frame")
        }),
        changes("tween", "has the frame there turn into the next one bit by bit, or stay until then", &[CLIP, FRAME, ON.needed()], |app, _, args| {
            drawing_mut(app, args)?.set_tween(args.need("beat")?, args.on("on"));
            app.did(if args.on("on") { "Tween Frame" } else { "Hold Frame" })
        }),
        changes("brush", "sets what is given of the Paint panel's brush, for the user", BRUSH, |app, _, args| {
            something(args, BRUSH)?;
            let color = color(args)?;
            let brush = &mut app.session.brush;
            brush.color = color.unwrap_or(brush.color);
            brush.size = args.get("size").unwrap_or(brush.size);
            brush.smoothing = args.get("smoothing").unwrap_or(brush.smoothing);
            brush.taper = args.get("taper").unwrap_or(brush.taper);
            brush.song_opacity = args.get("song_opacity").unwrap_or(brush.song_opacity);
            if let Some(key) = args.get::<String>("tool") {
                brush.tool = PaintTool::ALL.into_iter().find(|t| t.key() == key).ok_or("no such tool")?;
            }
            if let Some(key) = args.get::<String>("backdrop") {
                brush.backdrop = if key == "song" { Backdrop::Song } else { Backdrop::Paper };
            }
            done()
        }),
    ],
};

fn drawing_mut<'a>(app: &'a mut App, args: &Args) -> Result<&'a mut Drawing, String> {
    match &mut app.clip_mut(args)?.content {
        ClipContent::Animation(drawing) => Ok(drawing),
        _ => Err("not an animation clip".into()),
    }
}

/// The colour given, if one is.
fn color(args: &Args) -> Result<Option<[u8; 4]>, String> {
    let read = |text: String| text.strip_prefix('#').filter(|h| h.len() == 8).and_then(|h| u32::from_str_radix(h, 16).ok()).map(u32::to_be_bytes).ok_or("`color` is written as #rrggbbaa");
    Ok(args.get("color").map(read).transpose()?)
}

const VIEW_NAME: Param = Param::new("view", Kind::Choice(views), "Which view").needed();
const LAYOUT: Param = Param::new("layout", Kind::Text, "A layout's name (get_library layouts)").needed();
const NEW_NAME: Param = Param::new("name", Kind::Text, "What it is called");
const PANEL: Param = Param::new("panel", Kind::Text, "A view (arranger, mixer, inspector, editor, devices, automation, paint, scope, meters, preview, browser, nebula, history, bank, launcher) or a tabbed panel's name").needed();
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
const EDITOR_AS: Param = Param::new("as", Kind::Choice(|| vec!["clip", "pitch", "timeline"]), "The clip on its own, the notes sung in it, or where it is in the song").needed();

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
        changes("show", "brings a view in front", &[VIEW_NAME], |app, _, args| {
            app.session.show_view(View::from_key(&args.need::<String>("view")?).ok_or("no such view")?);
            done()
        }),
        changes("layout", "goes to a layout of the window", &[LAYOUT], |app, _, args| {
            app.session.layouts.current = layout(app, args)?;
            done()
        }),
        changes("editor_as", "has the editor show a clip on its own or on the song's timeline", &[EDITOR_AS], |app, _, args| {
            app.session.clip_view = match args.need::<String>("as")?.as_str() {
                "clip" => ClipView::Clip,
                "pitch" => ClipView::Pitch,
                _ => ClipView::Timeline,
            };
            app.session.show_view(View::Editor);
            done()
        }),
        changes("open_dialog", "opens a dialog", &[DIALOG], |app, _, args| {
            *dialog(app, args)? = true;
            done()
        }),
        changes("close_dialog", "closes it", &[DIALOG], |app, _, args| {
            *dialog(app, args)? = false;
            done()
        }),
        changes("report_problem", "opens the box with which the user tells those who make mms what went wrong", &[MESSAGE], |app, ctx, args| {
            app.report_with(ctx, args.get("message").unwrap_or_default());
            done()
        }),
        changes("window_size", "sets how large the window is", &[WIDTH, HEIGHT], |_, ctx, args| {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(args.need("width")?, args.need("height")?)));
            done()
        }),
        changes("probe", "plays a few seconds without a sound for the devices' pictures to show something, for screenshots where there is no audio device", &[], probe),
    ],
};

/// The layout given, by its place among them.
fn layout(app: &App, args: &Args) -> Result<usize, String> {
    let name: String = args.need("layout")?;
    app.session.layouts.list.iter().position(|l| l.name.eq_ignore_ascii_case(&name)).ok_or_else(|| format!("no layout {name} (get_library layouts lists them)"))
}

/// Whether the dialog given is open.
fn dialog<'a>(app: &'a mut App, args: &Args) -> Result<&'a mut bool, String> {
    let session = &mut app.session;
    Ok(match args.need::<String>("dialog")?.as_str() {
        "settings" => &mut session.show_settings,
        "audio" => &mut session.show_audio_settings,
        "render" => &mut session.show_render,
        _ => &mut session.multiplayer.open,
    })
}

fn probe(app: &mut App, _: &egui::Context, _: &Args) -> Did {
    const RATE: f32 = 48000.0;
    const SECONDS: f32 = 2.5;
    const BLOCK: usize = 1024;
    let (snapshot, _instances) = crate::audio::offline::prepare(&app.project, RATE, &mut app.audio.plugins, &mut app.video);
    let mut engine = crate::audio::offline::Offline::new(snapshot, RATE, app.session.transport.playhead);
    let (tx, mut rx) = rtrb::RingBuffer::new(1 << 16);
    engine.connect_probes(tx);
    let mut block = vec![0f32; BLOCK * 2];
    for _ in 0..(SECONDS * RATE) as usize / BLOCK {
        engine.render(&mut block);
    }
    let session = &mut app.session;
    session.probes.clear();
    session.probes_seen.clear();
    while let Ok((id, probe)) = rx.pop() {
        session.probes.entry(id).or_default().push_back(probe);
        *session.probes_seen.entry(id).or_default() += 1;
    }
    for heard in session.probes.values_mut() {
        let past = heard.len().saturating_sub(crate::audio::PROBE_HISTORY);
        heard.drain(..past);
    }
    done()
}

const TABBED: Param = Param::new("name", Kind::Text, "A tabbed panel's name").needed();
const TAB_VIEWS: Param = Param::new("views", Kind::List(&Kind::Choice(views)), "The views in its tabs, in order").needed();
const RENAMED: Param = Param::new("new_name", Kind::Text, "What it is called from now on").needed();

pub static PANELS: Tool<Run> = Tool {
    name: "panels",
    title: "Layouts and panels",
    about: "Arranges the panels of the window. What changes is the layout that is on.",
    open: false,
    actions: &[
        changes("place", "puts a panel somewhere", &[PANEL, DOCK, X, Y], |app, _, args| {
            let dock = Dock::from_key(&args.need::<String>("place")?).ok_or("no such place")?;
            let request = Request::Place(panel(app, args)?, dock);
            let at = egui::pos2(args.get("x").unwrap_or(160.0), args.get("y").unwrap_or(140.0));
            crate::ui::transport::apply_layout_request(&mut app.session, request, at);
            done()
        }),
        changes("remove", "takes a panel out of the layout", &[PANEL], |app, _, args| {
            let request = Request::Remove(panel(app, args)?);
            crate::ui::transport::apply_layout_request(&mut app.session, request, egui::Pos2::ZERO);
            done()
        }),
        changes("show_window", "shows a panel that is in a window of its own, or hides it, its window kept", &[PANEL, ON.needed()], |app, _, args| {
            let request = Request::Show(windowed(app, args)?, args.on("on"));
            crate::ui::transport::apply_layout_request(&mut app.session, request, egui::Pos2::ZERO);
            done()
        }),
        changes("pin_window", "keeps a panel's window in sight when the user clicks another panel, which hides those not pinned", &[PANEL, ON.needed()], |app, _, args| {
            let (panel, mut standing) = standing(app, args)?;
            standing.pinned = args.on("on");
            crate::ui::transport::apply_layout_request(&mut app.session, Request::Stand(panel, standing), egui::Pos2::ZERO);
            done()
        }),
        changes("collapse_window", "collapses a panel's window to its title bar, which stays when the user clicks another panel, or opens it again", &[PANEL, ON.needed()], |app, _, args| {
            let (panel, mut standing) = standing(app, args)?;
            standing.collapsed = args.on("on");
            crate::ui::transport::apply_layout_request(&mut app.session, Request::Stand(panel, standing), egui::Pos2::ZERO);
            done()
        }),
        changes("side_size", "sets how wide or high a side is", &[SIDE, PIXELS], |app, _, args| {
            let size = args.need("size")?;
            let layouts = &mut app.session.layouts;
            let layout = layouts.current_mut();
            *match Dock::from_key(&args.need::<String>("side")?).ok_or("no such side")? {
                Dock::Left => &mut layout.left_width,
                Dock::Right => &mut layout.right_width,
                across => layout.height_mut(across),
            } = size;
            layouts.generation += 1;
            done()
        }),
        changes("share", "sets how much of its side a panel has", &[PANEL, SHARE], |app, _, args| {
            let (panel, share) = (panel(app, args)?, args.need("share")?);
            for slot in app.session.layouts.current_mut().slots_mut().filter(|s| s.panel == panel) {
                slot.share = share;
            }
            done()
        }),
        changes("add_layout", "copies the layout as a new one, and goes to it", &[NEW_NAME], |app, _, args| {
            app.session.layouts.duplicate(args.get("name"));
            done()
        }),
        changes("rename_layout", "renames the layout", &[NEW_NAME.needed()], |app, _, args| {
            app.session.layouts.current_mut().name = args.need("name")?;
            done()
        }),
        loses("remove_layout", "deletes a layout", &[LAYOUT], |app, _, args| {
            let at = layout(app, args)?;
            if app.session.layouts.remove(at) { done() } else { Err("the last layout stays".into()) }
        }),
        changes("add_tabbed", "makes a panel that shows several views in tabs; gives its name. place puts it somewhere", &[TABBED, TAB_VIEWS], |app, _, args| {
            let tabs = tab_views(args)?;
            let list = &mut app.session.tabbed_panels;
            let name = TabbedPanel::free_name(list, &args.need::<String>("name")?, None);
            list.push(TabbedPanel { name: name.clone(), tabs });
            TabbedPanel::save(list);
            Ok(json!({ "name": name }).into())
        }),
        changes("set_tabs", "sets the views in a tabbed panel", &[TABBED, TAB_VIEWS], |app, _, args| {
            let at = tabbed(app, args)?;
            app.session.tabbed_panels[at].tabs = tab_views(args)?;
            TabbedPanel::save(&app.session.tabbed_panels);
            done()
        }),
        changes("rename_tabbed", "renames a tabbed panel; gives its name", &[TABBED, RENAMED], |app, _, args| {
            let at = tabbed(app, args)?;
            Ok(json!({ "name": crate::ui::layout::rename_tabbed(&mut app.session, at, &args.need::<String>("new_name")?) }).into())
        }),
        loses("remove_tabbed", "deletes a tabbed panel", &[TABBED], |app, _, args| {
            let at = tabbed(app, args)?;
            crate::ui::layout::remove_tabbed(&mut app.session, at);
            done()
        }),
    ],
};

/// The panel given.
fn panel(app: &App, args: &Args) -> Result<Panel, String> {
    let name: String = args.need("panel")?;
    Panel::find(&name, &app.session.tabbed_panels).ok_or_else(|| format!("no panel {name} (get_library layouts lists the tabbed ones)"))
}

/// The panel given, which has to be in a window of its own.
fn windowed(app: &App, args: &Args) -> Result<Panel, String> {
    let panel = panel(app, args)?;
    if app.session.layouts.current().window(&panel).is_none() {
        return Err(format!("{} is in no window (place puts it in one)", panel.key()));
    }
    Ok(panel)
}

/// The panel given, which is in a window, and how that stands.
fn standing(app: &App, args: &Args) -> Result<(Panel, crate::ui::window::Standing), String> {
    let panel = windowed(app, args)?;
    let standing = app.session.layouts.current().window(&panel).map(|w| w.standing).unwrap_or_default();
    Ok((panel, standing))
}

/// The tabbed panel given, by its place among them.
fn tabbed(app: &App, args: &Args) -> Result<usize, String> {
    let name: String = args.need("name")?;
    app.session.tabbed_panels.iter().position(|t| t.name.eq_ignore_ascii_case(&name)).ok_or_else(|| format!("no tabbed panel {name} (get_library layouts lists them)"))
}

fn tab_views(args: &Args) -> Result<Vec<View>, String> {
    args.need::<Vec<String>>("views")?.iter().map(|key| View::from_key(key).ok_or_else(|| format!("no view {key}"))).collect()
}

const METER_TRACK: Param = Param::new("track", Kind::Id, "What they measure: a track's id, or the master track's").needed();
const SECTION: Param = Param::new("section", Kind::Choice(|| Section::ALL.into_iter().map(|s| s.key()).collect()), "A part of the Meters panel").needed();
const LONG: Param = Param::new("size", Kind::Number { least: 1.0, most: 10000.0, unit: "points" }, "Its length along the panel").needed();
/// What the Scope can show, as `scope::Show::ALL` has it.
const SHOWS: [&str; scope::Show::ALL.len()] = ["sum", "layers", "both"];
const SCOPE_LENGTH: Param = Param::new("length", Kind::Choice(|| scope::LENGTHS.iter().map(|(name, _)| *name).collect()), "How long a stretch it shows");
const SCOPE_SHOW: Param = Param::new("show", Kind::Choice(|| SHOWS.to_vec()), "The sounds together, each on its own, or both");
const SCOPE_BAND: Param = Param::new("band", Kind::Choice(|| Band::ALL.into_iter().map(|b| b.key()).collect()), "What of them is drawn: low is under 150 Hz, high over 2 kHz");
const SCOPE_LEVEL: Param = Param::new("level", Kind::count(1, 8), "How many times larger the band is drawn: 1, 2, 4 or 8");
const SCOPE_FROM: Param = Param::new("from", Kind::from_zero("beats"), "A closer look: where in the length it starts");
const SCOPE_TO: Param = Param::new("to", Kind::from_zero("beats"), "Where that ends");
const SCOPE: &[Param] = &[SCOPE_LENGTH, SCOPE_SHOW, SCOPE_BAND, SCOPE_LEVEL, SCOPE_FROM, SCOPE_TO];

pub static METERS: Tool<Run> = Tool {
    name: "meters",
    title: "Meters and Scope",
    about: "Sets up the Meters and Scope panels. Place them first (panels place); get_song meters and scope tell what they read.",
    open: false,
    actions: &[
        changes("measure", "sets what the meters measure", &[METER_TRACK], |app, _, args| {
            let id = app.any_track(args)?.id;
            app.session.meters_panel.source = Some(id).filter(|id| *id != app.project.master.id);
            done()
        }),
        changes("section", "shows a part of the Meters panel or hides it", &[SECTION, ON.needed()], |_, _, args| {
            Section::from_key(&args.need::<String>("section")?).ok_or("no such section")?.set_shown(args.on("on"));
            done()
        }),
        changes("resize", "sizes a part of the Meters panel, at the cost of the next", &[SECTION, LONG], |app, _, args| {
            app.session.meters_panel.resize(Section::from_key(&args.need::<String>("section")?).ok_or("no such section")?, args.need("size")?)?;
            done()
        }),
        changes("reset", "starts measuring loudness and peaks anew", &[], |app, _, _| {
            app.session.meters_panel.reset();
            done()
        }),
        changes("scope_device", "shows a device in the Scope panel and its sum, or doesn't", &[super::DEVICE, ON.needed()], |app, _, args| {
            let id = args.need::<crate::model::Uid>("device")?;
            if !scope::devices(&app.project).iter().any(|d| d.0 == id) {
                return Err("that is no Scope device that is on (get_song scope tells them)".into());
            }
            let hidden = &mut app.session.scope_panel.hidden;
            if args.on("on") { hidden.remove(&id) } else { hidden.insert(id) };
            done()
        }),
        changes("scope", "sets what is given of the Scope panel", SCOPE, |app, _, args| {
            something(args, SCOPE)?;
            let project = &app.project;
            let panel = &mut app.session.scope_panel;
            if let Some(length) = args.get::<String>("length") {
                panel.set_length(scope::LENGTHS.iter().position(|(name, _)| *name == length).ok_or("no such length")?);
            }
            if let Some(band) = args.get::<String>("band") {
                panel.band = Band::ALL.into_iter().find(|b| b.key() == band).ok_or("no such band")?;
            }
            if let Some(level) = args.get::<f32>("level") {
                *panel.level_mut() = scope::LEVELS.iter().position(|l| *l == level).ok_or("`level` is 1, 2, 4 or 8")?;
            }
            let (from, to) = (args.get::<f64>("from"), args.get::<f64>("to"));
            if from.is_some() || to.is_some() {
                let [was_from, was_to] = panel.seen(project);
                panel.see(project, [from.unwrap_or(was_from), to.unwrap_or(was_to)])?;
            }
            if let Some(show) = args.get::<String>("show") {
                panel.show = scope::Show::ALL[SHOWS.iter().position(|s| *s == show).ok_or("no such sounds")?];
            }
            done()
        }),
    ],
};

const SETTINGS_: &[Param] = &[
    Param::new("preview_autoplay", Kind::Flag, "Files picked in the browser play at once"),
    Param::new("preview_volume", Kind::Number { least: -60.0, most: 6.0, unit: "dB" }, "How loud they do"),
    Param::new("auto_stretch", Kind::Flag, "Loops are stretched to the song's tempo when they are added"),
    Param::new("audio_export", Kind::Choice(|| AudioExport::ALL.into_iter().map(|a| a.key()).collect()), "What audio clips are exported as"),
    Param::new("video_quality", Kind::count(14, 35), "The CRF of exported video: lower is better and larger"),
    Param::new("device_params", Kind::Choice(|| DeviceParams::ALL.into_iter().map(|d| d.key()).collect()), "How the device panel shows the parameters of mms's own devices"),
    Param::new("device_sort", Kind::Choice(|| DeviceSort::ALL.into_iter().map(|d| d.key()).collect()), "What the list a device is added from is sorted by"),
    Param::new("clip_opacity", Kind::Number { least: 0.0, most: 100.0, unit: "percent" }, "How solid clips are in the arrangement"),
    Param::new("oversampling", Kind::Choice(oversampling), "How much faster than the output distortion and synths run while playing"),
    Param::new("render_oversampling", Kind::Choice(oversampling), "The same for exports"),
    Param::new("audio_threads", Kind::count(0, 256), "On how many threads the tracks play and render: 0 for as many as the computer runs at once"),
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
    Oversampling::ALL.into_iter().map(|o| o.key()).collect()
}

const THEME: Param = Param::new("theme", Kind::Text, "A theme's name (get_library themes)").needed();
const COLORS: Param = Param::new("colors", Kind::Choice(|| WaveColors::ALL.into_iter().map(|w| w.key()).collect()), "What waveforms are coloured by").needed();
const ITEM: Param = Param::new("item", Kind::Choice(|| BarItem::ALL.into_iter().map(|i| i.key()).collect()), "Something in the top bar").needed();
const SHORTCUT: Param = Param::new("shortcut", Kind::Text, "What the shortcut does, by its name there (get_library shortcuts)").needed();
const KEYS: Param = Param::new("keys", Kind::Text, "The keys, as get_library shortcuts writes them: Cmd+Shift+K").needed();

pub static SETTINGS: Tool<Run> = Tool {
    name: "settings",
    title: "Settings",
    about: "Changes mms's settings, which go for every project, and the few of the project. get_library settings tells how they are.",
    open: false,
    actions: &[
        changes("set", "sets what is given", SETTINGS_, set),
        changes("theme", "changes the colours", &[THEME], |_, ctx, args| {
            crate::ui::theme::switch(ctx, &args.need::<String>("theme")?)?;
            done()
        }),
        changes("waveform_colors", "sets what waveforms are coloured by", &[COLORS], |_, _, args| {
            let key: String = args.need("colors")?;
            crate::ui::theme::set_wave_colors(WaveColors::ALL.into_iter().find(|w| w.key() == key).ok_or("no such colours")?);
            done()
        }),
        changes("top_bar", "shows something in the top bar or hides it", &[ITEM, ON.needed()], |_, _, args| {
            BarItem::from_key(&args.need::<String>("item")?).ok_or("no such item")?.set_shown(args.on("on"));
            done()
        }),
        changes("add_folder", "adds a folder to the browser", &[FOLDER], |_, _, args| {
            let path: PathBuf = args.need("path")?;
            crate::config::edit_settings(|s| {
                if !s.browser_folders.contains(&path) {
                    s.browser_folders.push(path);
                }
            });
            done()
        }),
        changes("remove_folder", "takes a folder out of the browser; the folder itself stays", &[FOLDER], |_, _, args| {
            let path: PathBuf = args.need("path")?;
            crate::config::edit_settings(|s| s.browser_folders.retain(|f| *f != path));
            done()
        }),
        changes("shortcut_hints", "shows the bars that tell the shortcuts, or hides them", &[ON.needed()], |_, _, args| {
            crate::keymap::set_hints(args.on("on"));
            done()
        }),
        changes("set_shortcut", "gives something other keys; gives them as they are shown", &[SHORTCUT, KEYS], |_, _, args| {
            let action = shortcut(args)?;
            crate::keymap::assign(action, crate::keymap::Binding::decode(&args.need::<String>("keys")?).ok_or("those are no keys: as Cmd+Shift+K")?);
            Ok(json!({ "keys": crate::keymap::text(action) }).into())
        }),
        changes("ask_shortcut", "has the next keys the user presses be a shortcut's", &[SHORTCUT], |_, _, args| {
            crate::keymap::begin_capture(shortcut(args)?);
            done()
        }),
        changes("reset_shortcut", "gives a shortcut, or all without one, the keys they come with", &[Param { needed: false, ..SHORTCUT }], |_, _, args| {
            crate::keymap::reset(args.raw("shortcut").map(|_| shortcut(args)).transpose()?);
            done()
        }),
    ],
};

/// What the shortcut given does.
fn shortcut(args: &Args) -> Result<crate::keymap::Action, String> {
    let id: String = args.need("shortcut")?;
    crate::keymap::specs().iter().find(|s| s.id == id).map(|s| s.action).ok_or_else(|| format!("no shortcut {id} (get_library shortcuts lists them)"))
}

fn set(app: &mut App, _: &egui::Context, args: &Args) -> Did {
    something(args, SETTINGS_)?;
    let before = crate::config::settings();
    crate::config::edit_settings(|c| {
        c.preview_autoplay = args.get("preview_autoplay").unwrap_or(c.preview_autoplay);
        c.preview_volume = args.get("preview_volume").unwrap_or(c.preview_volume);
        c.auto_stretch = args.get("auto_stretch").unwrap_or(c.auto_stretch);
        c.audio_export = args.get::<String>("audio_export").and_then(|key| AudioExport::from_key(&key)).unwrap_or(c.audio_export);
        c.video_quality = args.get("video_quality").unwrap_or(c.video_quality);
        c.device_params = args.get::<String>("device_params").and_then(|key| DeviceParams::from_key(&key)).unwrap_or(c.device_params);
        c.device_sort = args.get::<String>("device_sort").and_then(|key| DeviceSort::from_key(&key)).unwrap_or(c.device_sort);
        c.clip_opacity = args.get::<f64>("clip_opacity").map_or(c.clip_opacity, |percent| percent.round() / 100.0);
        c.audio_threads = args.get("audio_threads").unwrap_or(c.audio_threads);
        c.render_oversampling = args.get::<String>("render_oversampling").and_then(|key| Oversampling::from_key(&key)).unwrap_or(c.render_oversampling);
        c.oversampling = args.get::<String>("oversampling").and_then(|key| Oversampling::from_key(&key)).unwrap_or(c.oversampling);
        if let Some(device) = args.get::<String>("audio_input") {
            c.audio_input = Some(device).filter(|d| d != "auto");
        }
        c.name = args.get("name").unwrap_or_else(|| c.name.clone());
        c.relay = args.get("relay").unwrap_or_else(|| c.relay.clone());
    });
    let now = crate::config::settings();
    if args.raw("oversampling").is_some() {
        app.audio.set_oversampling(now.oversampling);
    }
    if args.raw("audio_input").is_some() {
        app.audio.set_input_device(now.audio_input);
    }
    let threads = now.audio_threads != before.audio_threads;
    if threads && (app.audio.is_running() || app.audio.is_opening()) {
        app.audio.restart();
    }
    let s = &mut app.project.settings;
    for (setting, name) in [(&mut s.metronome, "metronome"), (&mut s.comping, "comping"), (&mut s.input_quantize, "input_quantize")] {
        *setting = args.get(name).unwrap_or(*setting);
    }
    s.count_in = args.get("count_in").unwrap_or(s.count_in);
    s.render_height = args.get("render_height").unwrap_or(s.render_height);
    s.render_fps = args.get("render_fps").unwrap_or(s.render_fps);
    s.render_tail = args.get("render_tail").unwrap_or(s.render_tail);
    if let Some(format) = args.get("render_format") {
        s.render_format = format;
    }
    done()
}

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
        changes("move", "moves the pointer", &[AT_X, AT_Y], |_, _, args| Ok(Reply::Input(vec![(Modifiers::NONE, vec![Event::PointerMoved(at(args)?)])]))),
        changes("click", "clicks", &[AT_X, AT_Y, RIGHT, DOUBLE, HELD], |_, _, args| {
            let (pos, button, held) = (at(args)?, button(args), held(args));
            let mut batches = vec![(held, vec![Event::PointerMoved(pos)])];
            for _ in 0..if args.on("double") { 2 } else { 1 } {
                batches.extend([true, false].map(|pressed| (held, vec![Event::PointerButton { pos, button, pressed, modifiers: held }])));
            }
            batches.push((held, Vec::new()));
            Ok(Reply::Input(batches))
        }),
        changes("drag", "drags from there", &[AT_X, AT_Y, TO_X, TO_Y, STEPS, RIGHT, MIDDLE, HELD], |_, _, args| {
            let (from, to) = (at(args)?, egui::pos2(args.need("to_x")?, args.need("to_y")?));
            let (button, held, steps) = (button(args), held(args), args.get::<usize>("steps").unwrap_or(12));
            let press = |pos, pressed| (held, vec![Event::PointerButton { pos, button, pressed, modifiers: held }]);
            let mut batches = vec![(held, vec![Event::PointerMoved(from)]), press(from, true)];
            batches.extend((1..=steps).map(|i| (held, vec![Event::PointerMoved(from.lerp(to, i as f32 / steps as f32))])));
            batches.extend([press(to, false), (held, Vec::new())]);
            Ok(Reply::Input(batches))
        }),
        changes("scroll", "scrolls there", &[AT_X, AT_Y, DX, DY, HELD], |_, _, args| {
            let (delta, held) = (egui::vec2(args.need("dx")?, args.need("dy")?), held(args));
            let wheel = Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, modifiers: held };
            // It is spread over the frames that follow.
            Ok(Reply::Input(vec![(held, vec![Event::PointerMoved(at(args)?)]), (held, vec![wheel]), (held, Vec::new()), (held, Vec::new()), (held, Vec::new())]))
        }),
        loses("key", "presses a key, which does what its shortcut does", &[KEY, HELD], |_, _, args| {
            let (name, held) = (args.need::<String>("key")?, held(args));
            let key = egui::Key::from_name(&name).ok_or_else(|| format!("no key {name}"))?;
            let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: held };
            // As egui-winit sends them on macOS: Cmd+C and Cmd+X as copy and cut, and Cmd+V's
            // press dropped, as it is when the system clipboard holds no text.
            let first = match key {
                egui::Key::C if held.command => vec![Event::Copy],
                egui::Key::X if held.command => vec![Event::Cut],
                egui::Key::V if held.command => Vec::new(),
                _ => vec![event(true)],
            };
            Ok(Reply::Input(vec![(held, first), (held, vec![event(false)]), (held, Vec::new())]))
        }),
        changes("type", "types text where the caret is", &[TEXT], |_, _, args| Ok(Reply::Input(vec![(Modifiers::NONE, vec![Event::Text(args.need("text")?)]), (Modifiers::NONE, Vec::new())]))),
    ],
};

fn at(args: &Args) -> Result<egui::Pos2, String> {
    Ok(egui::pos2(args.need("x")?, args.need("y")?))
}

fn button(args: &Args) -> PointerButton {
    match (args.on("middle"), args.on("right")) {
        (true, _) => PointerButton::Middle,
        (_, true) => PointerButton::Secondary,
        _ => PointerButton::Primary,
    }
}

/// The keys held down meanwhile.
fn held(args: &Args) -> Modifiers {
    let keys: Vec<String> = args.get("held").unwrap_or_default();
    let has = |key: &str| keys.iter().any(|k| k == key);
    Modifiers { alt: has("alt"), shift: has("shift"), ctrl: has("ctrl"), mac_cmd: has("cmd") && cfg!(target_os = "macos"), command: has("cmd") || has("ctrl") }
}
