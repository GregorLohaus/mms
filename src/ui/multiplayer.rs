//! Editing a project together: the window to host the one in front or join someone else's, and to
//! see who is in it; and the window about plugins that aren't on this computer, where something
//! else can be put in for each.

use std::collections::HashMap;

use eframe::egui::{self, Ui};

use super::{people, theme, widgets, window};
use crate::keymap::{self, Action};
use crate::model::{Device, DeviceKind, PluginFormat, Track, Uid};
use crate::multiplayer::{HOST, Person, Phase, Transfer};
use crate::plugin::PluginInfo;
use crate::session::Session;

/// What the windows ask the app for.
pub enum Request {
    Host { password: String },
    Join { code: String, password: String },
    Leave,
    Remove(u8),
    /// Goes to where someone is in the project.
    Find(u8),
    /// Something to stand in for plugins where they aren't installed, or nothing.
    Replace { devices: Vec<Uid>, with: Option<Replacement> },
    /// What stands in for plugins takes their place for everyone.
    Keep(Vec<Uid>),
    /// The box to tell the host what went wrong.
    Report,
}

#[derive(Clone)]
pub enum Replacement {
    BuiltIn(String),
    Plugin(PluginInfo),
}

/// A plugin in the project in front that isn't on this computer.
pub struct Missing {
    pub key: String,
    pub name: String,
    pub format: PluginFormat,
    pub kind: DeviceKind,
    pub devices: Vec<Uid>,
    /// The tracks they are on.
    pub tracks: Vec<String>,
    /// What stands in for them, where that is the same for all.
    pub stand_in: Option<String>,
}

/// How the session of the project in front is going.
pub struct Now {
    pub phase: Phase,
    /// What others join with, for the host.
    pub code: Option<String>,
    pub seat: u8,
    pub people: Vec<Person>,
    /// Where the others are in the project, in words, by their seats.
    pub places: HashMap<u8, String>,
    pub transfers: Vec<Transfer>,
    /// The host's Claude takes reports of what went wrong.
    pub reports: bool,
}

/// What the windows show, and what is typed into them.
#[derive(Default)]
pub struct Windows {
    pub open: bool,
    /// Join someone else's, rather than host one.
    pub join: bool,
    pub code: String,
    pub password: String,
    /// Dev builds: guests' reports aren't taken.
    pub no_reports: bool,
    pub request: Option<Request>,
    pub error: Option<String>,
    pub now: Option<Now>,
    /// How far joining a session is.
    pub joining: Option<Phase>,
    pub missing: Vec<Missing>,
    pub show_missing: bool,
}

impl Now {
    fn place(&self, person: &Person) -> &str {
        self.places.get(&person.seat).map_or("", |at| at)
    }

    /// How the host is connected to someone, and what they run mms on.
    fn behind(person: &Person) -> String {
        let way = person.way.map_or(String::new(), |w| format!(" · {w}"));
        format!("{}{way}", person.system)
    }
}

impl Windows {
    /// Whether a session hosted from here takes guests' reports: dev builds can start Claude.
    pub fn takes_reports(&self) -> bool {
        cfg!(feature = "report") && !self.no_reports
    }
}

pub fn show(ctx: &egui::Context, session: &mut Session) {
    if session.multiplayer.open {
        let open = window::dialog(ctx, "Multiplayer", |_| {}, |ui| {
            let project = session.projects.get(session.front_project).map_or(String::new(), |p| p.name.clone());
            let w = &mut session.multiplayer;
            widgets::table(ui, |table| {
                if let Some(now) = &w.now {
                    connected(table, now, &project, &w.password, &mut w.request);
                } else if let Some(phase) = &w.joining {
                    joining(table, phase, &mut w.request);
                } else {
                    start(table, w, &project);
                }
                if let Some(error) = &w.error {
                    table.warning(error);
                }
            });
        });
        session.multiplayer.open = open;
    }
    missing(ctx, session);
}

fn start(table: &mut widgets::Table<'_>, w: &mut Windows, project: &str) {
    if let Some(picked) = table.choices(&["Host", "Join"], Some(w.join as usize)) {
        w.join = picked == 1;
        w.error = None;
    }
    let settings = crate::config::settings();
    let mut name = settings.name.clone();
    if table.row("Your name", |ui| widgets::text_field(ui, &mut name, &settings.person())).changed() {
        crate::config::edit_settings(|s| s.name = name);
    }
    let entered = |field: &egui::Response, table: &mut widgets::Table<'_>| field.lost_focus() && table.ui().input(|i| i.key_pressed(egui::Key::Enter));
    if w.join {
        table.row("Code", |ui| widgets::text_field(ui, &mut w.code, "From the host"));
        let password = table.row("Password", |ui| widgets::text_field(ui, &mut w.password, "From the host"));
        table.note("Their project opens in a tab of its own, with its samples, and what either of you does shows for both.");
        let ready = !w.code.trim().is_empty() && !w.password.trim().is_empty();
        if table.button("Join", ready).clicked() || (ready && entered(&password, table)) {
            w.request = Some(Request::Join { code: w.code.clone(), password: w.password.clone() });
        }
    } else {
        table.text("Project", project);
        let password = table.row("Password", |ui| widgets::text_field(ui, &mut w.password, "One to tell the others"));
        if cfg!(feature = "report") {
            let mut takes = !w.no_reports;
            if table.switch("Reports to Claude", &mut takes) {
                w.no_reports = !takes;
            }
        }
        table.note("Everyone with the code you get and this password can edit the project with you, from anywhere. There is nothing to set up on a router.");
        if w.takes_reports() {
            table.note("Dev build: their reports of what went wrong start a Claude session here.");
        }
        let ready = !w.password.trim().is_empty();
        if table.button("Host", ready).clicked() || (ready && entered(&password, table)) {
            w.request = Some(Request::Host { password: w.password.clone() });
        }
    }
}

fn joining(table: &mut widgets::Table<'_>, phase: &Phase, request: &mut Option<Request>) {
    match phase {
        Phase::Coming(done) => table.line(|ui| ui.add(egui::ProgressBar::new(*done).text("Getting the project…").desired_width(ui.available_width()))),
        Phase::Trouble(why) => table.text("", why),
        _ => table.text("", "Looking for the host…"),
    };
    if table.button("Cancel", true).clicked() {
        *request = Some(Request::Leave);
    }
}

fn connected(table: &mut widgets::Table<'_>, now: &Now, project: &str, password: &str, request: &mut Option<Request>) {
    let host = now.code.is_some();
    table.text("Project", project);
    if let Some(code) = &now.code {
        table.row("Code", |ui| {
            widgets::line_with_buttons(
                ui,
                |ui| widgets::text_cell(ui, code, 0.0),
                |ui| {
                    if widgets::segment(ui, false, "Copy").on_hover_text("Others type it, with the password, under File → Multiplayer… → Join").clicked() {
                        ui.ctx().copy_text(code.clone());
                    }
                },
            );
        });
        if !password.is_empty() {
            table.text("Password", password);
        }
    }
    match &now.phase {
        Phase::Starting => table.note("Connecting…"),
        Phase::Trouble(why) => table.warning(why),
        _ => {}
    }
    table.heading("People");
    for person in &now.people {
        let who = match (person.seat == now.seat, person.seat == HOST) {
            (true, _) => format!("{} (you)", person.name),
            (_, true) => format!("{} (host)", person.name),
            _ => person.name.clone(),
        };
        let other = person.seat != now.seat;
        table.row(&who, |ui| {
            widgets::line_with_buttons(
                ui,
                |ui| {
                    let at = now.place(person);
                    let cell = widgets::note_cell_of(ui, people::color(person.seat), if at.is_empty() { Now::behind(person) } else { at.into() });
                    cell.on_hover_text(Now::behind(person))
                },
                |ui| {
                    if host && other && widgets::segment(ui, false, "×").on_hover_text(format!("Remove {} from the session", person.name)).clicked() {
                        *request = Some(Request::Remove(person.seat));
                    }
                    if other && widgets::segment(ui, false, "Go To").on_hover_text(format!("Show what {} is looking at", person.name)).clicked() {
                        *request = Some(Request::Find(person.seat));
                    }
                },
            );
        });
    }
    if now.people.iter().any(|p| p.way.is_some_and(|w| w.relay)) {
        table.note("Relayed: the two networks don't let them connect straight to one another, so it goes through a server, encrypted. Large files take longer.");
    }
    if !now.transfers.is_empty() {
        table.heading("Files on their way");
        for t in &now.transfers {
            let done = if t.size == 0 { 1.0 } else { t.done as f32 / t.size as f32 };
            let text = format!("{} {} · {:.1} of {:.1} MB", if t.up { "⏶" } else { "⏷" }, t.name, t.done as f64 / 1e6, t.size as f64 / 1e6);
            table.line(|ui| ui.add(egui::ProgressBar::new(done).text(text).desired_width(ui.available_width())));
        }
    }
    if now.reports && !host {
        let label = format!("Something Went Wrong… ({})", keymap::text(Action::Report));
        if table.button(&label, true).on_hover_text("Tells the host's Claude what went wrong, with what you did last and how things are here").clicked() {
            *request = Some(Request::Report);
        }
    }
    if table.button(if host { "Stop Sharing" } else { "Leave" }, true).clicked() {
        *request = Some(Request::Leave);
    }
}

/// How much of a name the top bar shows, and for how many others: of more, their first letters.
const NAME_LEN: usize = 14;
const NAMED: usize = 3;

/// How the top bar shows a session: that there is one, its window opening on a click; then who else
/// is in it, each in the colour of their cursor, a click going to where they are.
pub fn bar_item(ui: &mut Ui, session: &mut Session) {
    let w = &mut session.multiplayer;
    let (text, color, tip) = match (&w.now, &w.joining) {
        (Some(now), _) => match &now.phase {
            Phase::Trouble(why) => ("Shared", theme::arm(), why.as_str()),
            _ if now.people.len() < 2 => ("Shared", theme::accent(), "No one else is in it yet"),
            _ => ("Shared", theme::accent(), ""),
        },
        (None, Some(_)) => ("Joining…", theme::text_dim(), ""),
        (None, None) => return,
    };
    let button = widgets::bar_button(ui, w.open, egui::RichText::new(text).color(color));
    let button = if tip.is_empty() { button } else { button.on_hover_text(tip) };
    if button.clicked() {
        w.open = !w.open;
    }
    let Some(now) = &w.now else { return };
    let named = now.people.len() <= NAMED + 1;
    for person in now.people.iter().filter(|p| p.seat != now.seat) {
        let short = match person.name.char_indices().nth(NAME_LEN) {
            _ if !named => person.name.chars().take(1).collect(),
            Some((end, _)) => format!("{}…", person.name[..end].trim_end()),
            None => person.name.clone(),
        };
        let tip = [person.name.as_str(), now.place(person), &Now::behind(person), "Click to go there"].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
        if widgets::bar_button_of(ui, people::color(person.seat), &short).on_hover_text(tip).clicked() {
            w.request = Some(Request::Find(person.seat));
        }
    }
}

/// The rows of a menu that puts something in for a plugin of `kind`. Gives what was picked.
pub fn replacements(ui: &mut Ui, kind: DeviceKind, plugins: &[PluginInfo], now: Option<&str>) -> Option<Option<Replacement>> {
    let mut picked = None;
    if widgets::menu_choice(ui, now.is_none(), "Nothing").clicked() {
        picked = Some(None);
    }
    widgets::menu_heading(ui, "Built in");
    for name in Device::catalog(kind) {
        if widgets::menu_choice(ui, now == Some(name), *name).clicked() {
            picked = Some(Some(Replacement::BuiltIn(name.to_string())));
        }
    }
    let mut plugins = plugins.iter().filter(|p| p.kind() == kind).peekable();
    if plugins.peek().is_some() {
        widgets::menu_heading(ui, "Plugins");
    }
    for info in plugins {
        if widgets::menu_choice(ui, now == Some(&info.name), format!("{}  ·  {}  ·  {}", info.name, info.vendor, info.format.label())).clicked() {
            picked = Some(Some(Replacement::Plugin(info.clone())));
        }
    }
    picked
}

fn missing(ctx: &egui::Context, session: &mut Session) {
    let w = &mut session.multiplayer;
    if !w.show_missing || w.missing.is_empty() {
        w.show_missing = false;
        return;
    }
    let shared = w.now.is_some();
    let plugins = &session.plugin_list;
    let request = &mut w.request;
    let mut done = false;
    let open = window::dialog(ctx, "Missing Plugins", |_| {}, |ui| {
        widgets::table(ui, |table| {
            table.warning("These plugins aren't installed on this computer, so they aren't loaded and nothing of theirs is heard or seen here.");
            table.note(match shared {
                true => "They stay in the project for those who have them. What you replace one with plays only where it isn't installed.",
                false => "They stay in the project with their settings. What you replace one with plays only where it isn't installed.",
            });
        });
        for m in &w.missing {
            widgets::table(ui, |table| {
                table.title(&m.name, &format!("{} · {}", m.format.label(), m.tracks.join(", ")), |_| {});
                table.row("Replace with", |ui| {
                    widgets::Dropdown::new(("replace", &m.key)).show(ui, m.stand_in.as_deref().unwrap_or("Nothing"), |ui| {
                        if let Some(with) = replacements(ui, m.kind, plugins, m.stand_in.as_deref()) {
                            *request = Some(Request::Replace { devices: m.devices.clone(), with });
                        }
                    });
                });
                if m.stand_in.is_some() && table.button("Use It for Everyone", true).on_hover_text(format!("Takes {} out of the project", m.name)).clicked() {
                    *request = Some(Request::Keep(m.devices.clone()));
                }
            });
        }
        widgets::table(ui, |table| done = table.buttons(&["Done"]).is_some());
    });
    w.show_missing = open && !done;
}

/// The rows of the card of a plugin that isn't installed: that, and the menu that replaces it.
pub fn missing_rows(ui: &mut Ui, track: &Track, device: &Device, session: &mut Session) {
    widgets::warning_row(ui, "Not installed on this computer. Its settings are kept; put the plugin in a plugin folder and rescan, or replace it here.");
    let now = track.stand_in(device.id).map(|d| d.name.as_str());
    widgets::table_row(ui, |ui| {
        let text = now.map_or("Replace With…".into(), |name| format!("Replaced with {name}"));
        widgets::Dropdown::new(("replace", device.id)).show(ui, text, |ui| {
            if let Some(with) = replacements(ui, device.kind, &session.plugin_list, now) {
                session.multiplayer.request = Some(Request::Replace { devices: vec![device.id], with });
            }
        });
    });
}

/// The rows of the card of what stands in for a plugin.
pub fn stand_in_rows(ui: &mut Ui, track: &Track, device: &Device, session: &mut Session) {
    if let Some(original) = device.stands_in_for.and_then(|id| track.devices.iter().find(|d| d.id == id)) {
        let text = match device.on() || !device.enabled || !original.enabled {
            true => format!("In place of {}, where that isn't installed", original.name),
            false => format!("Silent here: {} is installed, and this plays in its place where it isn't", original.name),
        };
        widgets::note_row(ui, text);
        widgets::table_row(ui, |ui| {
            if widgets::fill_segment(ui, false, "Use It for Everyone").on_hover_text(format!("Takes {} out of the project", original.name)).clicked() {
                session.multiplayer.request = Some(Request::Keep(vec![original.id]));
            }
        });
    }
}
