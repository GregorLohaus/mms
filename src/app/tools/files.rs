//! Projects as files and tabs, exporting, plugins, and editing a project with others.

use std::path::PathBuf;

use eframe::egui::ColorImage;
use serde_json::json;

use super::{App, CLIP, DEVICE, Did, FOLDER, PATH, Reply, Run, TRACK, changes, done, loses, reads, told};
use crate::mcp::tool::{Answer, Args, Kind, Param, Tool};
use crate::model::Device;
use crate::render::Format;
use crate::ui::multiplayer::Replacement;

const SAVE_PATH: Param = Param { needed: false, about: "Where to, as an .mmsp file's whole path; without it, where it was saved last", ..PATH };
const TAB: Param = Param::new("tab", Kind::count(1, 1000), "A tab's number, from 1 (get_library projects)").needed();
const DISCARD: Param = Param::new("discard", Kind::Flag, "Closes it also when it has changes that aren't saved, which are lost");

pub static PROJECT: Tool<Run> = Tool {
    name: "project",
    title: "Projects",
    about: "Makes, opens, saves and closes projects. Each open one is a tab, and the tools work on the one in front.",
    open: false,
    actions: &[
        changes("new", "makes a project with two empty tracks, in a tab of its own", &[], |app, _, _| {
            app.new_tab();
            app.file_done()
        }),
        changes("open", "opens an .mmsp file in a tab of its own", &[PATH], |app, _, args| {
            app.open_path(&args.need::<PathBuf>("path")?);
            app.file_done()
        }),
        loses("save", "saves the project with its history, over what is in that file; gives the path", &[SAVE_PATH], |app, _, args| {
            let path = args.get("path").or_else(|| app.path.clone()).ok_or("it was never saved: `path` says where to")?;
            if !app.save_to(path) {
                return Err(app.file_error.take().unwrap_or_default());
            }
            Ok(json!({ "path": app.path }).into())
        }),
        changes("show", "brings a tab in front", &[TAB], |app, _, args| {
            app.show_project(args.need::<usize>("tab")? - 1)?;
            done()
        }),
        loses("close", "closes the project in front", &[DISCARD], |app, _, args| {
            if app.dirty() && !args.on("discard") {
                return Err("it has changes that aren't saved: save it, or `discard` them".into());
            }
            app.close_front();
            done()
        }),
        reads("check_history", "checks that the undo history leads to the project as it is; gives how many steps that took", &[], check_history),
        loses("quit", "quits mms, without asking about changes that aren't saved", &[], |app, ctx, _| {
            app.allow_close = true;
            ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Close);
            done()
        }),
    ],
};

impl App {
    /// The answer of what opens a project, which may have failed.
    fn file_done(&mut self) -> Did {
        self.file_error.take().map_or_else(done, Err)
    }
}

fn check_history(app: &mut App, _: &eframe::egui::Context, _: &Args) -> Did {
    let (replayed, selection) = app.history.replay(app.history.cursor())?;
    let mut project = app.project.clone();
    for device in project.tracks.iter_mut().chain(std::iter::once(&mut project.master)).flat_map(|t| &mut t.devices) {
        if let Some(plugin) = &mut device.plugin {
            plugin.state = None;
        }
    }
    if replayed != project {
        return Err("the history leads to another project than this one".into());
    }
    if selection != app.session.selection {
        return Err("the history leads to another selection than this one".into());
    }
    Ok(json!({ "steps": app.history.cursor() }).into())
}

const RENDER_TO: Param = Param { about: "The file's whole path. Its ending says what it is: mp4 or mov with video, wav, mp3 or flac", ..PATH };
const PART: Param = Param::new("part", Kind::Choice(|| vec!["song", "loop"]), "The whole song or the loop; without it, what was exported last");

pub static RENDER: Tool<Run> = Tool {
    name: "render",
    title: "Export",
    about: "Exports the song or a clip to a file. It goes on after the answer: get_state tells how far it is, and then what came of it.",
    open: false,
    actions: &[
        loses("start", "exports the song, over the file if it is there; gives its path. The settings tool sets its size and quality", &[RENDER_TO, PART], |app, _, args| {
            if let Some(part) = args.get::<String>("part") {
                app.project.settings.render_loop = part == "loop";
            }
            Ok(json!({ "path": app.begin_render(args.need("path")?)? }).into())
        }),
        changes("cancel", "stops that", &[], |app, _, _| {
            app.session.render_cancel = true;
            done()
        }),
        changes("export_clip", "writes a clip into a folder, as a file of its own", &[CLIP, FOLDER], |app, _, args| {
            let clip = app.clip_at(args)?.id;
            app.session.export_requests.push((vec![clip], args.need("path")?));
            done()
        }),
    ],
};

const REPLACEMENT: Param = Param::new("name", Kind::Text, "One of mms's own devices or a plugin that is here, of the same kind; without it, nothing");

pub static PLUGINS: Tool<Run> = Tool {
    name: "plugins",
    title: "Plugins",
    about: "Finds plugins, and puts others in the place of those that aren't here. get_library plugins and missing_plugins list them.",
    open: false,
    actions: &[
        changes("scan", "looks for plugins again; get_state tells while it does", &[], |app, _, _| {
            app.session.rescan_plugins = true;
            done()
        }),
        changes("add_folder", "looks in this folder too", &[FOLDER], |app, _, args| {
            let path: PathBuf = args.need("path")?;
            let folders = &mut app.session.plugin_paths;
            if !folders.contains(&path) {
                folders.push(path);
            }
            search_folders(app)
        }),
        changes("remove_folder", "doesn't look there any more", &[FOLDER], |app, _, args| {
            let path: PathBuf = args.need("path")?;
            app.session.plugin_paths.retain(|p| *p != path);
            search_folders(app)
        }),
        changes("replace", "has something else play in the place of a plugin that isn't here, on this computer only", &[DEVICE, REPLACEMENT], |app, _, args| {
            let (_, device) = app.device_at(args)?;
            let (id, kind) = (device.id, device.kind);
            if device.plugin.is_none() {
                return Err(format!("{} is no plugin", device.name));
            }
            let with = args.get::<String>("name").map(|name| {
                let own = Device::catalog(kind).iter().find(|n| n.eq_ignore_ascii_case(&name)).map(|n| Replacement::BuiltIn(n.to_string()));
                let plugin = || app.session.plugin_list.iter().find(|p| p.kind() == kind && p.name.eq_ignore_ascii_case(&name)).cloned().map(Replacement::Plugin);
                own.or_else(plugin).ok_or_else(|| format!("no {name} to put in its place"))
            });
            match app.replace_plugins(&[id], with.transpose()?.as_ref())?.pop() {
                Some(plugin) => Ok(Reply::Landed(plugin)),
                None => done(),
            }
        }),
        changes("keep_replacement", "puts what plays in a plugin's place there for good, for everyone in a session", &[DEVICE], |app, _, args| {
            let id = app.device_at(args)?.1.id;
            app.keep_replacements(&[id]);
            done()
        }),
        reads("ofx", "how the processes that OFX effects run in are, and what came of each track's picture", &[], |app, _, _| {
            let hosts = crate::ofx::statuses().into_iter().map(|(id, status)| json!({ "device": id.0, "name": app.find_device(id).map(|(_, d)| &d.name).ok(), "is": format!("{status:?}") }));
            let messages = app.video.ofx.messages();
            let pictures = app.project.tracks.iter().filter_map(|t| {
                let (size, error) = (app.video.ofx.image(t.id).map(|i| i.2), messages.iter().find(|m| m.0 == t.id).map(|m| &m.1));
                (size.is_some() || error.is_some()).then(|| told(json!({ "track": t.id.0, "size": size, "error": error })))
            });
            Ok(json!({ "processes": hosts.map(told).collect::<Vec<_>>(), "pictures": pictures.collect::<Vec<_>>() }).into())
        }),
        reads("ofx_picture", "gives the picture that the OFX effects of a track made last", &[TRACK], |app, _, args| {
            let track = app.any_track(args)?.id;
            let (_, pixels, size) = app.video.ofx.image(track).ok_or("no OFX effect made a picture for that track")?;
            let picture = crate::picture::png(&ColorImage::from_rgba_unmultiplied(size, &pixels))?;
            Ok(Reply::Now(Answer { value: json!({ "size": size }), picture: Some(picture) }))
        }),
    ],
};

/// Has plugins looked for in the folders there are now, also from the next start on.
fn search_folders(app: &mut App) -> Did {
    crate::plugin::scan::save_extra_paths(&app.session.plugin_paths)?;
    app.session.rescan_plugins = true;
    done()
}

const PASSWORD: Param = Param::new("password", Kind::Text, "The session's password").needed().secret();
const CODE: Param = Param::new("code", Kind::Text, "The code the host was given").needed().secret();
const PERSON: Param = Param::new("person", Kind::Text, "Someone in the session, by name or number").needed();

pub static MULTIPLAYER: Tool<Run> = Tool {
    name: "multiplayer",
    title: "Multiplayer",
    about: "Edits the project together with others over the internet. Only for when the user asks for it: it lets others into the project.",
    open: true,
    actions: &[
        reads("status", "how it goes, who is in the session and where they are", &[], |app, _, _| Ok(told(app.session_told(true)).into())),
        changes("host", "shares the project in front; gives the code that others join with, along with the password", &[PASSWORD], |app, _, args| {
            let password: String = args.need("password")?;
            let code = app.host_session(&password, cfg!(feature = "report"))?;
            app.session.multiplayer.password = password;
            Ok(json!({ "code": code }).into())
        }),
        changes("join", "joins a session: its project comes in a tab of its own", &[CODE, PASSWORD], |app, _, args| {
            app.join_session(&args.need::<String>("code")?, &args.need::<String>("password")?)?;
            done()
        }),
        loses("leave", "leaves the session, which ends it when it is one's own", &[], |app, _, _| Ok(json!({ "left": app.leave_session()? }).into())),
        changes("find", "shows what someone is looking at", &[PERSON], |app, _, args| {
            app.find_person(seat(app, args)?)?;
            done()
        }),
        loses("remove", "sends someone out of one's own session", &[PERSON], |app, _, args| {
            app.remove_person(seat(app, args)?)?;
            done()
        }),
    ],
};

/// The number of the person given.
fn seat(app: &App, args: &Args) -> Result<u8, String> {
    let who: String = args.need("person")?;
    let people = app.multiplayer.as_ref().map_or(&[][..], |m| &m.people);
    people.iter().find(|p| p.name.eq_ignore_ascii_case(&who) || p.seat.to_string() == who).map(|p| p.seat).ok_or_else(|| format!("there is no {who} here"))
}

/// The formats that can be exported, by the ending of their files.
pub(super) fn formats() -> Vec<&'static str> {
    Format::ALL.into_iter().map(|f| f.ext()).collect()
}
