//! Projects as files and tabs, exporting, plugins, and editing a project with others.

use super::{CLIP, DEVICE, FOLDER, Gives, PATH, Run, changes, loses, reads};
use crate::mcp::tool::{Kind, Param, Tool};
use crate::render::Format;

const SAVE_PATH: Param = Param { needed: false, about: "Where to, as an .mmsp file's whole path; without it, where it was saved last", ..PATH };
const TAB: Param = Param::new("tab", Kind::count(1, 1000), "A tab's number, from 1 (get_library projects)").needed();
const DISCARD: Param = Param::new("discard", Kind::Flag, "Closes it also when it has changes that aren't saved, which are lost");

pub static PROJECT: Tool<Run> = Tool {
    name: "project",
    title: "Projects",
    about: "Makes, opens, saves and closes projects. Each open one is a tab, and the tools work on the one in front.",
    open: false,
    actions: &[
        changes("new", "makes a project with two empty tracks, in a tab of its own", &[], Run::Says("new", Gives::Nothing)),
        changes("open", "opens an .mmsp file in a tab of its own", &[PATH], Run::Says("open {path}", Gives::Nothing)),
        loses("save", "saves the project with its history, over what is in that file; gives the path", &[SAVE_PATH], Run::Says("save {path}", Gives::Text("path"))),
        changes("show", "brings a tab in front", &[TAB], Run::Says("project {tab}", Gives::Nothing)),
        loses("close", "closes the project in front", &[DISCARD], Run::Says("close-project {discard=discard}", Gives::Nothing)),
        changes("check_history", "checks that the undo history leads to the project as it is", &[], Run::Says("history-verify", Gives::Text("checked"))),
        loses("quit", "quits mms, without asking about changes that aren't saved", &[], Run::Says("quit", Gives::Nothing)),
    ],
};

const RENDER_TO: Param = Param { about: "The file's whole path. Its ending says what it is: mp4 or mov with video, wav, mp3 or flac", ..PATH };
const PART: Param = Param::new("part", Kind::Choice(|| vec!["song", "loop"]), "The whole song or the loop; without it, what was exported last");

pub static RENDER: Tool<Run> = Tool {
    name: "render",
    title: "Export",
    about: "Exports the song or a clip to a file. It goes on after the answer: get_state tells how far it is, and then what came of it.",
    open: false,
    actions: &[
        loses("start", "exports the song, over the file if it is there; gives its path. The settings tool sets its size and quality", &[RENDER_TO, PART], Run::Says("render {path} {part}", Gives::Text("path"))),
        changes("cancel", "stops that", &[], Run::Says("render-cancel", Gives::Nothing)),
        changes("export_clip", "writes a clip into a folder, as a file of its own", &[CLIP, FOLDER], Run::Says("export-clip {clip} {path}", Gives::Nothing)),
    ],
};

const REPLACEMENT: Param = Param::new("name", Kind::Text, "One of mms's own devices or a plugin that is here, of the same kind; without it, nothing");

pub static PLUGINS: Tool<Run> = Tool {
    name: "plugins",
    title: "Plugins",
    about: "Finds plugins, and puts others in the place of those that aren't here. get_library plugins and missing_plugins list them.",
    open: false,
    actions: &[
        changes("scan", "looks for plugins again; get_state tells while it does", &[], Run::Says("rescan-plugins", Gives::Nothing)),
        changes("add_folder", "looks in this folder too", &[FOLDER], Run::Says("plugin-folder add {path}", Gives::Nothing)),
        changes("remove_folder", "doesn't look there any more", &[FOLDER], Run::Says("plugin-folder remove {path}", Gives::Nothing)),
        changes("replace", "has something else play in the place of a plugin that isn't here, on this computer only", &[DEVICE, REPLACEMENT], Run::Does(|app, ctx, args| {
            let name = if args.raw("name").is_some() { "{name}" } else { "none" };
            let words = app.words(&format!("replace-plugin {{device}} {name}"), args)?;
            app.say(ctx, &words, Gives::Nothing)
        })),
        changes("keep_replacement", "puts what plays in a plugin's place there for good, for everyone in a session", &[DEVICE], Run::Says("keep-replacement {device}", Gives::Nothing)),
        reads("ofx_hosts", "how the processes that OFX effects run in are", &[], Run::Says("ofx-hosts", Gives::Text("hosts"))),
    ],
};

const PASSWORD: Param = Param::new("password", Kind::Text, "The session's password").needed().secret();
const CODE: Param = Param::new("code", Kind::Text, "The code the host was given").needed().secret();
const PERSON: Param = Param::new("person", Kind::Text, "Someone in the session, by name or number").needed();

pub static MULTIPLAYER: Tool<Run> = Tool {
    name: "multiplayer",
    title: "Multiplayer",
    about: "Edits the project together with others over the internet. Only for when the user asks for it: it lets others into the project.",
    open: true,
    actions: &[
        reads("status", "how it goes, who is in the session and where they are", &[], Run::Says("session", Gives::Text("session"))),
        changes("host", "shares the project in front; gives the code that others join with, along with the password", &[PASSWORD], Run::Says("session host {password}", Gives::Text("code"))),
        changes("join", "joins a session: its project comes in a tab of its own", &[CODE, PASSWORD], Run::Says("session join {code} {password}", Gives::Nothing)),
        loses("leave", "leaves the session, which ends it when it is one's own", &[], Run::Says("session leave", Gives::Text("left"))),
        changes("find", "shows what someone is looking at", &[PERSON], Run::Says("session find {person}", Gives::Nothing)),
        loses("remove", "sends someone out of one's own session", &[PERSON], Run::Says("session kick {person}", Gives::Nothing)),
    ],
};

/// The formats that can be exported, by the ending of their files.
pub(super) fn formats() -> Vec<&'static str> {
    Format::ALL.into_iter().map(|f| f.ext()).collect()
}
