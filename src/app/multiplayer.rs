//! Editing a project together (see `crate::multiplayer`): hosting the project in front, joining
//! someone else's, and each frame sending what was done here and taking in what others did. Its
//! window is `ui::multiplayer`.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::{Value, json};

use super::App;
use crate::changes::Op;
use crate::file::media_in;
use crate::file::xml::Element;
use crate::history::{History, describe};
use crate::media_store;
use crate::model::{Device, PluginFormat, Project, Uid, ids};
use crate::multiplayer::{self, Code, Copy, Cursor, Event, HOST, Hosting, Line, On, Person, Phase, Report, Route, Said, Spot, State, Told, Welcome, Who};
use crate::report::Notice;
use crate::session::Goes;
use crate::session::{ClipView, Selection};
use crate::ui::layout::View;
use crate::ui::multiplayer::{Missing, Now, Replacement, Request};
use crate::ui::people;

/// How often the states of plugins whose windows are open are looked at, at most, and how many
/// times as long as that takes is left between.
const LOOK_EVERY: Duration = Duration::from_secs(2);
const LOOK_COST: u32 = 40;

/// How often the others are told where one is, at most: while the mouse moves, and while only the
/// playhead does.
const POINT_EVERY: Duration = Duration::from_millis(40);
const PLAY_EVERY: Duration = Duration::from_millis(100);

/// How long a message of the app's own stays before one of a session's goes over it.
const OWN_NEWS: Duration = Duration::from_secs(3);

/// A project's session with others.
pub(super) struct Multiplayer {
    line: Line,
    /// The host's: the project is shared until this is dropped.
    hosting: Option<Hosting>,
    copy: Copy,
    seat: u8,
    /// Every id the others have given is below it.
    next_id: u64,
    pub(super) people: Vec<Person>,
    /// Where the others are, by their seats.
    cursors: HashMap<u8, Cursor>,
    /// One of them is somewhere else than when they were last drawn.
    moved: bool,
    /// Where the others were last told one is, and when.
    pointed: Option<(Cursor, Instant)>,
    /// The project's name at the host's.
    #[cfg(feature = "report")]
    pub(super) title: String,
    /// The host takes reports of what went wrong.
    reports: bool,
    /// Those that came, for the host.
    pub(super) arrived: Vec<(Person, Box<Report>)>,
    /// Whether the host took the last one sent, once they say.
    pub(super) reported: Option<Result<(), String>>,
    /// What the host has to tell of them.
    pub(super) notices: Vec<Notice>,
    states: States,
    /// Something new came, which may have media whose files aren't here.
    look_for_files: bool,
    /// Those that were asked for.
    asked: HashSet<String>,
    /// A file came, so what plays it is to find it.
    file_came: bool,
    /// What to show in the status line.
    news: Option<String>,
}

/// The states of plugins, as they go back and forth.
#[derive(Default)]
struct States {
    /// The last told of each, by its device, with its number.
    told: HashMap<Uid, (u64, Arc<[u8]>)>,
    /// Those of them the plugins here aren't in yet.
    new: Vec<Uid>,
    /// Each plugin's state here (a hash) when the others had the same.
    same: HashMap<Uid, u64>,
    /// Its state when it was last looked at and wasn't that: it is told once it stays.
    changing: HashMap<Uid, u64>,
    /// The devices others turned parameters of, whose states are different for that alone.
    turned: HashSet<Uid>,
    /// Put in here, or into another state by a preset, so nobody else knows its state.
    mine: HashSet<Uid>,
    /// The plugins whose windows were open.
    open: HashSet<Uid>,
    /// When to look next.
    next: Option<Instant>,
}

fn hash_of(state: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    state.hash(&mut hasher);
    hasher.finish()
}

fn plugins_of(project: &mut Project) -> impl Iterator<Item = &mut Device> {
    project.tracks.iter_mut().chain(std::iter::once(&mut project.master)).flat_map(|t| &mut t.devices).filter(|d| d.plugin.is_some())
}

/// The plugins in what `ops` put in.
fn plugins_in(ops: &[Op]) -> Vec<Uid> {
    fn collect(el: &Element, out: &mut Vec<Uid>) {
        if el.name == "device" && el.get("pluginId").is_some() {
            out.extend(el.get("id").and_then(|id| id.parse().ok()).map(Uid));
        }
        el.children.iter().for_each(|c| collect(c, out));
    }
    let mut out = Vec::new();
    for op in ops {
        if let Op::Insert { element, .. } = op {
            collect(element, &mut out);
        }
    }
    out
}

/// The devices `ops` set parameters of.
fn devices_turned(ops: &[Op]) -> impl Iterator<Item = Uid> + '_ {
    ops.iter().filter(|op| matches!(op, Op::Set { .. })).filter_map(|op| op.path().iter().find_map(|key| key.strip_prefix("device#")?.parse().ok())).map(Uid)
}

impl States {
    fn hear(&mut self, State { device, number, state }: &State) {
        let device = Uid(*device);
        let known = self.told.get(&device);
        if known.is_none_or(|(known, _)| number > known) {
            // One's own comes back when the connection does.
            let new = known.is_none_or(|(_, known)| **known != **state);
            self.told.insert(device, (*number, Arc::from(state.as_slice())));
            if new {
                self.new.push(device);
                self.mine.remove(&device);
            }
        }
    }

    /// Those told that the room hasn't got, as the connection was lost on the way.
    fn unheard(&self, there: &[State]) -> Vec<State> {
        let there: HashMap<u64, &State> = there.iter().map(|s| (s.device, s)).collect();
        let lacking = self.told.iter().filter(|(id, (number, state))| there.get(&id.0).is_none_or(|t| t.number <= *number && t.state.as_slice() != &**state));
        lacking.map(|(id, (number, state))| State { device: id.0, number: *number, state: state.to_vec().into() }).collect()
    }

    /// Gives plugins that came without a state the one they are in elsewhere, before they load.
    fn complete(&self, project: &mut Project) {
        for device in plugins_of(project) {
            let Some(plugin) = device.plugin.as_mut().filter(|p| p.state.is_none()) else { continue };
            plugin.state = self.told.get(&device.id).map(|(_, state)| state.clone());
        }
    }
}

/// The parts of the project in front that others' changes go into.
struct Bench<'a> {
    history: &'a mut History,
    project: &'a mut Project,
    selection: &'a mut Selection,
}

#[cfg(test)]
impl Multiplayer {
    /// Joins the session this hosts, on this computer alone.
    pub(super) fn joined_by(&self, name: &str, password: &str) -> Line {
        let hosting = self.hosting.as_ref().expect("hosts it");
        let who = Who { name: name.into(), system: "a test".into() };
        multiplayer::join_over(Route::Local(hosting.address()), &hosting.code, password, who, std::sync::Arc::new(|| {}))
    }
}

impl Multiplayer {
    /// Has the others get the states these plugins are in here.
    pub(super) fn tell_states(&mut self, devices: impl IntoIterator<Item = Uid>) {
        self.states.mine.extend(devices);
    }

    fn new(line: Line, hosting: Option<Hosting>, welcome: &Welcome) -> Self {
        let mut states = States::default();
        for state in &welcome.states {
            states.told.insert(Uid(state.device), (state.number, Arc::from(state.state.as_slice())));
        }
        Self {
            line,
            hosting,
            copy: Copy::new(welcome.doc.clone()),
            seat: welcome.seat,
            next_id: welcome.next_id,
            people: Vec::new(),
            cursors: HashMap::new(),
            moved: false,
            pointed: None,
            #[cfg(feature = "report")]
            title: welcome.project.clone(),
            reports: welcome.reports,
            arrived: Vec::new(),
            reported: None,
            notices: Vec::new(),
            states,
            look_for_files: true,
            asked: HashSet::new(),
            file_came: false,
            news: None,
        }
    }

    fn name_of(&self, seat: u8) -> &str {
        self.people.iter().find(|p| p.seat == seat).map_or("Someone", |p| &p.name)
    }

    /// The others in it.
    pub(super) fn others(&self) -> Vec<&str> {
        self.people.iter().filter(|p| p.seat != self.seat).map(|p| p.name.as_str()).collect()
    }

    pub(super) fn is_host(&self) -> bool {
        self.hosting.is_some()
    }

    /// The host, for a guest who can tell their Claude what went wrong.
    pub(super) fn takes_reports(&self) -> Option<&str> {
        (self.reports && !self.is_host()).then(|| self.name_of(HOST))
    }

    /// For a thread of the host's that has something to say later.
    #[cfg(feature = "report")]
    pub(super) fn speaker(&self) -> Option<impl Fn(Said) + Send + 'static> {
        self.line.speaker()
    }

    /// Whether someone else has the project as it is here.
    pub(super) fn is_kept(&self) -> bool {
        !self.is_host() && matches!(self.line.phase(), Phase::Open)
    }

    pub(super) fn say(&self, said: Said) {
        self.line.say(said);
    }

    fn take(&mut self, event: Event) {
        let told = match event {
            Event::Told(told) => told,
            Event::File(_) => {
                self.file_came = true;
                return;
            }
            Event::Report(from, report) => {
                self.arrived.push((from, report));
                return;
            }
        };
        if let Some(said) = self.copy.hear(&told) {
            self.line.say(said);
        }
        match &*told {
            Told::Change { by, ops, label } => {
                self.states.turned.extend(devices_turned(ops));
                self.look_for_files |= ops.iter().any(|op| !matches!(op, Op::Set { key, .. } if key != "media"));
                let label = if label.is_empty() { describe(ops, self.copy.room()) } else { label.clone() };
                self.news = Some(format!("{}: {label}", self.name_of(*by)));
            }
            Told::Refused(why) => self.news = Some(format!("The last change didn't go to the others: {why}")),
            Told::State(state) => self.states.hear(state),
            Told::People(people) => {
                let named = |list: &[Person], seats: &[Person]| list.iter().filter(|p| !seats.iter().any(|q| q.seat == p.seat) && p.seat != self.seat).map(|p| p.name.clone()).collect::<Vec<_>>();
                let (came, left) = (named(people, &self.people), named(&self.people, people));
                let first = self.people.is_empty();
                self.people = people.clone();
                self.cursors.retain(|seat, _| people.iter().any(|p| p.seat == *seat));
                self.news = match (came.is_empty(), left.is_empty()) {
                    (false, _) if !first => Some(format!("{} joined", came.join(" and "))),
                    (_, false) => Some(format!("{} left", left.join(" and "))),
                    _ => self.news.take(),
                };
            }
            // In again after the connection was lost (or the host's first).
            Told::Welcome(welcome) => {
                (self.seat, self.next_id) = (welcome.seat, self.next_id.max(welcome.next_id));
                for state in self.states.unheard(&welcome.states) {
                    self.line.say(Said::State(state));
                }
                welcome.states.iter().for_each(|state| self.states.hear(state));
                self.cursors.clear();
                self.pointed = None;
                self.asked.clear();
                self.look_for_files = true;
            }
            Told::Cursor { seat, cursor } => {
                if cursor.is_somewhere() {
                    self.cursors.insert(*seat, *cursor);
                    self.moved = true;
                }
            }
            Told::Reported(result) => self.reported = Some(result.clone()),
            Told::Notice { title, text } => self.notices.push(Notice { key: text.clone(), title: title.clone(), text: text.clone(), attach: None }),
            Told::Taken(_) | Told::Want(_) => {}
        }
    }

    /// Takes what came since it last did, and asks for the files it needs. Gives what there is to
    /// show in the status line.
    pub(super) fn listen(&mut self) -> Option<String> {
        for event in self.line.events() {
            self.take(event);
        }
        if !self.is_host() && self.line.phase() != Phase::Open {
            // Who knows where they are while the connection is lost; the room tells once it is back.
            self.moved |= !self.cursors.is_empty();
            self.cursors.clear();
        }
        if std::mem::take(&mut self.look_for_files) {
            let lacking: Vec<String> = media_in(self.copy.room()).into_iter().filter(|id| !self.asked.contains(id) && media_store::resolve(id).is_none()).collect();
            if !lacking.is_empty() {
                self.asked.extend(lacking.iter().cloned());
                self.line.say(Said::Want(lacking));
            }
        }
        self.news.take()
    }

    /// Tells the others where one is, if that is somewhere else than they know. Gives how long to
    /// wait where that was only just.
    fn point(&mut self, cursor: Cursor) -> Option<Duration> {
        if let Some((told, at)) = &self.pointed {
            if *told == cursor {
                return None;
            }
            let playing = Cursor { playhead: cursor.playhead, ..*told } == cursor && cursor.playing;
            let every = if playing { PLAY_EVERY } else { POINT_EVERY };
            if let Some(wait) = every.checked_sub(at.elapsed()).filter(|w| !w.is_zero()) {
                return Some(wait);
            }
        }
        self.pointed = Some((cursor, Instant::now()));
        self.line.say(Said::Cursor(cursor));
        None
    }

    /// Sends what was done here and takes in what others did, unless it is to `wait`. Says whether
    /// that changed the project.
    fn sync(&mut self, bench: &mut Bench, wait: bool) -> Result<bool, String> {
        bench.project.reserve_ids(self.next_id);
        let before = bench.history.jumps();
        if let Some(said) = self.copy.sync(bench.history, bench.project, bench.selection, wait)? {
            if let Said::Change { ops, .. } = &said {
                self.states.mine.extend(plugins_in(ops));
            }
            self.line.say(said);
        }
        if self.file_came && !wait {
            self.file_came = false;
            bench.history.take_in(bench.project, bench.selection, |_| {})?;
        }
        let changed = bench.history.jumps() != before;
        if changed {
            self.states.complete(bench.project);
        }
        Ok(changed)
    }

    fn now(&self, project: &Project) -> Now {
        Now {
            phase: self.line.phase(),
            code: self.hosting.as_ref().map(|h| h.code.to_string()),
            seat: self.seat,
            people: self.people.clone(),
            places: self.cursors.iter().map(|(seat, cursor)| (*seat, people::describe(cursor, project))).collect(),
            transfers: self.line.transfers(),
            reports: self.reports,
        }
    }
}

/// What others are told of the one who joins or hosts.
fn who() -> Who {
    Who { name: crate::config::settings().person(), system: crate::platform::system() }
}

fn relay() -> Option<String> {
    Some(crate::config::settings().relay).filter(|r| !r.trim().is_empty())
}

impl App {
    /// Shares the project in front with whoever has the code this gives and `password`.
    pub(super) fn host_session(&mut self, password: &str, reports: bool) -> Result<String, String> {
        self.host_over(Route::Internet(relay()), password, reports)
    }

    pub(super) fn host_over(&mut self, route: Route, password: &str, reports: bool) -> Result<String, String> {
        if self.multiplayer.is_some() {
            return Err("This project is shared already".into());
        }
        if password.trim().is_empty() {
            return Err("A session needs a password".into());
        }
        self.settle_preset();
        let project = self.audio.plugins.with_states(&self.project);
        let title = self.display_name();
        let (hosting, line) = multiplayer::host_over(route, &project, title.clone(), who(), password, reports, self.waker.clone());
        let code = hosting.code.to_string();
        // The project as it is in the room, until that says so itself.
        let doc = multiplayer::shared(crate::file::document(&self.project, &Selection::default(), false));
        let welcome = Welcome { seat: HOST, project: title, doc, next_id: self.project.next_id(), states: multiplayer::states_of(&project), reports };
        self.multiplayer = Some(Multiplayer::new(line, Some(hosting), &welcome).into());
        self.history.share();
        self.take_seat();
        Ok(code)
    }

    /// Starts joining the session whose host gave out `code` and `password`; the project opens in a
    /// tab of its own once it is there.
    pub(super) fn join_session(&mut self, code: &str, password: &str) -> Result<(), String> {
        if self.joining.is_some() {
            return Err("Joining a session already".into());
        }
        if let Some(why) = self.busy() {
            return Err(why.into());
        }
        let code = Code::parse(code).ok_or("The code is ten letters and digits, like 7K2QF-M4XDP")?;
        self.joining = Some(multiplayer::join(&code, password, who(), relay(), self.waker.clone()));
        self.session.multiplayer.error = None;
        Ok(())
    }

    /// New ids in the project in front are from here on those of one's seat in its session.
    pub(super) fn take_seat(&self) {
        ids::take_seat(self.multiplayer.as_ref().map(|m| m.seat.into()));
    }

    /// Leaves the session the project in front is in, or ends it as its host; or stops joining one.
    pub(super) fn leave_session(&mut self) -> Result<&'static str, String> {
        if self.joining.take().is_some() {
            return Ok("Stopped joining");
        }
        let left = self.multiplayer.take();
        self.take_seat();
        match left {
            Some(m) if m.is_host() => Ok("Stopped sharing the project"),
            Some(_) => Ok("Left the session. The project stays here as a copy of your own"),
            None => Err("This project isn't shared".into()),
        }
    }

    /// How the session of the project in front goes, for agents and reports.
    pub(super) fn session_told(&self, with_code: bool) -> Value {
        let phase = |phase: Phase| match phase {
            Phase::Starting => "connecting".to_string(),
            Phase::Coming(done) => format!("getting the project {:.0}%", done * 100.0),
            Phase::Open => "open".into(),
            Phase::Trouble(why) | Phase::Over(why) => why,
        };
        let Some(m) = &self.multiplayer else {
            return match &self.joining {
                Some(line) => json!({ "session": "joining", "it_is": phase(line.phase()) }),
                None => json!({ "session": "not shared", "error": self.session.multiplayer.error }),
            };
        };
        let now = m.now(&self.project);
        let people = now.people.iter().map(|p| json!({ "number": p.seat, "name": p.name, "you": p.seat == now.seat, "system": p.system, "connected": p.way.map(|w| w.to_string()), "at": now.places.get(&p.seat) }));
        let files = now.transfers.iter().map(|t| json!({ "file": t.name, "to": if t.up { "others" } else { "here" }, "done": t.done, "size": t.size }));
        json!({ "session": phase(now.phase), "code": now.code.filter(|_| with_code), "people": people.collect::<Vec<_>>(), "files": files.collect::<Vec<_>>() })
    }

    pub(super) fn remove_person(&mut self, seat: u8) -> Result<(), String> {
        match &self.multiplayer {
            Some(m) if m.is_host() && seat != HOST => {
                m.say(Said::Remove(seat));
                Ok(())
            }
            Some(m) if m.is_host() => Err("That is you".into()),
            Some(_) => Err("Only the host can do that".into()),
            None => Err("This project isn't shared".into()),
        }
    }

    /// Goes to where in the project someone else is: what their mouse points at, else their
    /// playhead.
    pub(super) fn find_person(&mut self, seat: u8) -> Result<(), String> {
        let m = self.multiplayer.as_ref().ok_or("This project isn't shared")?;
        let name = m.people.iter().find(|p| p.seat == seat && seat != m.seat).map(|p| p.name.clone()).ok_or("There is no one else with that number")?;
        let cursor = m.cursors.get(&seat).copied().ok_or_else(|| format!("Where {name} is isn't known yet"))?;
        let (view, spot) = match (cursor.view, cursor.spot) {
            (Some(view), Some(spot)) => (view, spot),
            _ => (View::Arranger, Spot { on: On::Ruler, x: cursor.playhead, y: 0.5 }),
        };
        let session = &mut self.session;
        // These show what is selected.
        if matches!(view, View::Editor | View::Devices | View::Automation | View::Paint)
            && let Some(track) = people::track_of(spot.on, &self.project)
        {
            session.selection.track = Some(track);
            session.selection.tracks.clear();
        }
        match spot.on {
            On::Lane(track, lane) if view == View::Automation => session.selection.lane = Some((track, lane)),
            On::Frame(clip) => session.selection.editor_clip = Some(clip),
            _ if view == View::Editor => session.clip_view = ClipView::Timeline,
            _ => {}
        }
        // As when one scrolls away from the playhead oneself.
        if session.transport.playing && spot.beat().is_some() {
            session.transport.follow = false;
        }
        session.go_to_view(view);
        session.people.look_for(view, spot);
        Ok(())
    }

    /// Opens the project of the session being joined once it is there.
    fn arrive(&mut self) {
        let Some(line) = &mut self.joining else { return };
        let mut events = line.events().into_iter();
        let welcome = events.find_map(|e| match e {
            Event::Told(told) => if let Told::Welcome(w) = &*told { Some(w.clone()) } else { None },
            _ => None,
        });
        let Some(welcome) = welcome else {
            if let Phase::Over(why) = line.phase() {
                self.joining = None;
                self.session.multiplayer.error = Some(why);
                self.session.multiplayer.open = true;
            }
            return;
        };
        let line = self.joining.take().expect("just seen");
        let mut joined = Multiplayer::new(line, None, &welcome);
        events.for_each(|event| joined.take(event));
        if let Err(e) = self.open_shared(&welcome, joined) {
            self.session.multiplayer.error = Some(e);
            self.session.multiplayer.open = true;
        }
    }

    fn open_shared(&mut self, welcome: &Welcome, mut joined: Multiplayer) -> Result<(), String> {
        let (mut project, _) = crate::file::read_document(&welcome.doc)?;
        project.reserve_ids(welcome.next_id);
        joined.states.complete(&mut project);
        self.make_room()?;
        let selection = Selection { track: project.tracks.first().map(|t| t.id), ..Default::default() };
        let mut history = History::start(&project, &selection, "Join");
        history.share();
        self.replace_project(project, selection, history, None);
        // Nobody has it any more once the session is over, so closing it asks from then on.
        self.saved = Project::empty();
        self.name = Some(welcome.project.clone());
        joined.news = Some(format!("Editing \"{}\" with {}", welcome.project, joined.name_of(HOST)));
        self.multiplayer = Some(joined.into());
        self.take_seat();
        self.session.multiplayer.password.clear();
        self.session.multiplayer.code.clear();
        Ok(())
    }

    /// Once a frame, when what was done here is in the history: sends it to the others and takes in
    /// what they did, in every project open.
    pub(super) fn sync_multiplayer(&mut self, ctx: &egui::Context) {
        self.multiplayer_requests();
        self.arrive();
        let mut news: Vec<String> = Vec::new();
        for m in self.parked.iter_mut().flatten().filter_map(|p| p.multiplayer.as_mut()) {
            news.extend(m.listen());
            // One isn't in it while another project is in front.
            let playhead = m.pointed.map_or(0.0, |(told, _)| told.playhead);
            if let Some(wait) = m.point(Cursor { playhead, ..Default::default() }) {
                ctx.request_repaint_after(wait);
            }
        }
        if let Some(mut m) = self.multiplayer.take() {
            news.extend(m.listen());
            let (view, spot) = self.session.people.mine();
            let transport = &self.session.transport;
            if let Some(wait) = m.point(Cursor { view, spot, playhead: transport.playhead, playing: transport.playing }) {
                ctx.request_repaint_after(wait);
            }
            if std::mem::take(&mut m.moved) {
                ctx.request_repaint();
            }
            // Not under the mouse, and not into what is being recorded to.
            let wait = ctx.input(|i| i.pointer.any_down()) || self.recorder.is_some();
            let mut bench = Bench { history: &mut self.history, project: &mut self.project, selection: &mut self.session.selection };
            let mut synced = m.sync(&mut bench, wait);
            let over = if let Phase::Over(why) = m.line.phase() { Some(why) } else { None };
            if over.is_some() && wait && synced.is_ok() {
                // The last that came goes in all the same.
                synced = m.sync(&mut bench, false);
            }
            match synced {
                Ok(true) => {
                    // It is as others left it: nothing was moved onto anything here, nor a linked clip edited.
                    self.seen_jumps = self.history.jumps();
                    self.placed = self.project.placement();
                    self.links = self.project.sync_links(&HashMap::new());
                }
                Ok(false) => {}
                Err(e) => self.file_error = Some(format!("What others changed couldn't be taken in: {e}")),
            }
            self.sync_states(&mut m);
            match over {
                Some(why) => {
                    self.take_seat();
                    self.session.multiplayer.error = Some(format!("{why}. The project stays here as a copy of your own."));
                    self.session.multiplayer.open = true;
                }
                None => self.multiplayer = Some(m),
            }
        }
        if let Some(text) = news.pop() {
            // Another message that has just come up stays.
            let other = self.session.status.as_ref().is_some_and(|(_, at)| Some(*at) != self.news_at && at.elapsed() < OWN_NEWS);
            if !other {
                let now = Instant::now();
                self.session.status = Some((text, now));
                self.news_at = Some(now);
            }
        }
        if self.project.spare_stand_ins(crate::plugin::installed) {
            self.audio.resync();
        }
        self.find_missing();
        let others = self.multiplayer.iter().flat_map(|m| m.people.iter().filter(|p| p.seat != m.seat).map(|p| (p.seat, p.name.clone(), m.cursors.get(&p.seat).copied().unwrap_or_default())));
        self.session.people.set(others, &self.project);
        let panel = &mut self.session.multiplayer;
        panel.now = self.multiplayer.as_ref().map(|m| m.now(&self.project));
        panel.joining = self.joining.as_ref().map(|line| line.phase());
        if panel.open && panel.now.as_ref().is_some_and(|n| !n.transfers.is_empty()) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Puts plugins into the states others have them in, and tells the others what was changed here
    /// other than in the parameters, as in a plugin's own window.
    fn sync_states(&mut self, m: &mut Multiplayer) {
        let states = &mut m.states;
        let plugins = &mut self.audio.plugins;
        // Rather later than have mms wait while one loads.
        if plugins.busy() {
            return;
        }
        for id in std::mem::take(&mut states.new) {
            let Some((_, state)) = states.told.get(&id) else { continue };
            if let Some(plugin) = plugins_of(&mut self.project).find(|d| d.id == id).and_then(|d| d.plugin.as_mut()) {
                plugin.state = Some(state.clone());
                super::presets::put(id, plugin, state, plugins, &mut self.video.ofx);
                // It may write down the same a bit differently than the one it came from.
                let same = plugins.state(id).map_or_else(|| hash_of(state), |same| hash_of(&same));
                states.same.insert(id, same);
                states.changing.remove(&id);
            }
        }
        let now = Instant::now();
        // Those of video plugins are in the project as they are, with a window or without.
        let drawn: HashMap<Uid, Vec<u8>> = plugins_of(&mut self.project)
            .filter_map(|d| Some((d.id, d.plugin.as_ref().filter(|p| p.format == PluginFormat::Ofx)?.state.as_ref()?.to_vec())))
            .collect();
        let open: HashSet<Uid> = plugins_of(&mut self.project).map(|d| d.id).filter(|id| drawn.contains_key(id) || plugins.editor_open(*id)).collect();
        let closed: Vec<Uid> = states.open.difference(&open).copied().collect();
        let opened: Vec<Uid> = open.difference(&states.open).copied().collect();
        states.open = open;
        let due = !states.open.is_empty() && states.next.is_none_or(|next| now >= next);
        let mut look: Vec<(Uid, bool)> = closed.into_iter().map(|id| (id, true)).collect();
        if due {
            look.extend(states.open.iter().map(|id| (*id, false)));
        } else {
            look.extend(opened.into_iter().map(|id| (id, false)));
        }
        let mut tell = Vec::new();
        for &(id, last) in &look {
            let Some(state) = drawn.get(&id).cloned().or_else(|| plugins.state(id)) else { continue };
            let hash = hash_of(&state);
            let turned = states.turned.remove(&id);
            match states.same.get(&id) {
                // As it was when its window opened, which is as it came.
                same if same.is_none() || turned => {
                    states.same.insert(id, hash);
                    states.changing.remove(&id);
                }
                None => {}
                Some(same) if *same == hash => {
                    states.changing.remove(&id);
                }
                Some(_) if last || states.changing.get(&id) == Some(&hash) => tell.push((id, state)),
                Some(_) => {
                    states.changing.insert(id, hash);
                }
            }
        }
        if due {
            states.next = Some(Instant::now() + LOOK_EVERY.max(now.elapsed() * LOOK_COST));
        }
        // Those put in here, once they are loaded; one that isn't installed is in the state it has.
        let mine: Vec<Uid> = states.mine.iter().copied().collect();
        for id in mine {
            let Some(plugin) = plugins_of(&mut self.project).find(|d| d.id == id).and_then(|d| d.plugin.as_ref()) else {
                states.mine.remove(&id);
                continue;
            };
            let kept = plugin.format == PluginFormat::Ofx || !crate::plugin::installed(plugin);
            let state = plugins.state(id).or_else(|| plugin.state.as_ref().filter(|_| kept).map(|s| s.to_vec()));
            if kept || state.is_some() {
                states.mine.remove(&id);
            }
            tell.extend(state.map(|state| (id, state)));
        }
        for (id, state) in tell {
            states.same.insert(id, hash_of(&state));
            states.changing.remove(&id);
            let number = states.told.get(&id).map_or(0, |(n, _)| *n);
            states.told.insert(id, (number, Arc::from(state.as_slice())));
            m.line.say(Said::State(State { device: id.0, number: 0, state: state.into() }));
        }
    }

    /// Finds the plugins of the project in front that aren't on this computer, and says so when
    /// there are new ones.
    fn find_missing(&mut self) {
        let panel = &mut self.session.multiplayer;
        let first_scan = self.session.scanning_plugins && self.session.plugin_list.is_empty();
        let key = (self.front, self.history.revision(), self.history.jumps(), self.session.plugin_list.len());
        if first_scan || self.missing_for == Some(key) {
            return;
        }
        self.missing_for = Some(key);
        let mut missing: Vec<Missing> = Vec::new();
        for track in self.project.tracks.iter().chain(std::iter::once(&self.project.master)) {
            for device in &track.devices {
                let Some(plugin) = device.plugin.as_ref().filter(|p| !crate::plugin::installed(p)) else { continue };
                let stand_in = track.stand_in(device.id).map(|d| d.name.clone());
                let key = crate::plugin::plugin_key(plugin);
                let entry = match missing.iter_mut().find(|m| m.key == key) {
                    Some(entry) => entry,
                    None => {
                        missing.push(Missing { key, name: device.name.clone(), format: plugin.format, kind: device.kind, devices: Vec::new(), tracks: Vec::new(), stand_in: stand_in.clone() });
                        missing.last_mut().expect("just added")
                    }
                };
                entry.devices.push(device.id);
                if entry.stand_in != stand_in {
                    entry.stand_in = None;
                }
                if !entry.tracks.contains(&track.name) {
                    entry.tracks.push(track.name.clone());
                }
            }
        }
        // Each is told of once while the project is open.
        if missing.iter().filter(|m| self.warned.insert(m.key.clone())).count() > 0 {
            panel.show_missing = true;
        }
        panel.missing = missing;
    }

    /// Has `with` stand in for the plugins `devices` where they aren't installed; None for nothing. Gives those that
    /// do once they are loaded, being plugins themselves.
    pub(super) fn replace_plugins(&mut self, devices: &[Uid], with: Option<&Replacement>) -> Result<Vec<Uid>, String> {
        let mut coming = Vec::new();
        for &original in devices {
            let stand_in = match with {
                None => None,
                Some(Replacement::BuiltIn(name)) => Some(Device::create(name, self.project.new_id()).ok_or_else(|| format!("no device called {name}"))?),
                Some(Replacement::Plugin(info)) => {
                    let choice = crate::ui::device_list::Choice::Plugin(info.clone());
                    coming.push(crate::ui::devices::bring(&mut self.project, &mut self.session, &mut self.audio.plugins, &choice, Goes::StandIn(original))?);
                    continue;
                }
            };
            let track = self.project.with_master_mut().find(|t| t.devices.iter().any(|d| d.id == original));
            track.ok_or_else(|| format!("no device {}", original.0))?.set_stand_in(original, stand_in);
        }
        if coming.is_empty() {
            self.session.action_label = Some(if with.is_some() { "Replace Plugin" } else { "Remove Replacement" }.into());
        }
        Ok(coming)
    }

    /// Has what stands in for `devices` take their place for everyone.
    pub(super) fn keep_replacements(&mut self, devices: &[Uid]) {
        devices.iter().for_each(|id| self.project.keep_stand_in(*id));
        self.session.action_label = Some("Replace Plugin for Everyone".into());
    }

    /// Carries out what the windows asked for.
    fn multiplayer_requests(&mut self) {
        let Some(request) = self.session.multiplayer.request.take() else { return };
        let done = match request {
            Request::Host { password } => {
                let reports = self.session.multiplayer.takes_reports();
                self.host_session(&password, reports).map(|_| ())
            }
            Request::Join { code, password } => self.join_session(&code, &password),
            Request::Leave => self.leave_session().map(|said| self.session.status = Some((said.into(), Instant::now()))),
            Request::Remove(seat) => self.remove_person(seat),
            Request::Find(seat) => {
                if let Err(why) = self.find_person(seat) {
                    self.session.status = Some((why, Instant::now()));
                }
                Ok(())
            }
            Request::Replace { devices, with } => self.replace_plugins(&devices, with.as_ref()).map(drop),
            Request::Keep(devices) => {
                self.keep_replacements(&devices);
                Ok(())
            }
        };
        self.session.multiplayer.error = done.err();
    }

    /// Who would lose the session were the project in front closed.
    pub(super) fn guests(&self) -> Vec<String> {
        self.multiplayer.as_ref().filter(|m| m.is_host()).map_or(Vec::new(), |m| m.others().into_iter().map(String::from).collect())
    }

    /// Leaves every session, and waits a moment until the others know.
    pub(super) fn leave_all(&mut self) {
        self.joining = None;
        self.multiplayer = None;
        self.parked.iter_mut().flatten().for_each(|p| p.multiplayer = None);
        multiplayer::finish();
    }
}
