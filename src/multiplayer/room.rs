//! The room: the project as everyone in it has it, kept by the host's mms on a thread of its own, so
//! it goes on while the host's window is busy or hidden.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use iroh::EndpointId;

use super::wire::{Report, Said, State, Told, Welcome};
use super::{Cursor, HOST, PLACES, Person, Way, personal, shareable, shared};
use crate::changes::{Op, apply, diff};
use crate::file::xml::Element;
use crate::file::{document, media_in, read_document};
use crate::media_store;
use crate::model::{Project, Uid, ids};
use crate::session::Selection;

/// What goes out to someone.
pub enum Out {
    Told(Arc<Told>),
    /// The file of a media, which the store here has.
    File(String),
    /// Someone's report, to the host alone.
    Report(Person, Box<Report>),
    /// They are out, and why.
    Close(String),
}

/// Takes what goes out to someone; false once they can't be reached.
pub type Outbox = Box<dyn Fn(Out) -> bool + Send>;

/// What happens to a room.
pub enum Input {
    /// Someone comes in: a guest with the `key` of their end of the connection.
    Join { key: Option<EndpointId>, name: String, system: String, out: Outbox, seat: tokio::sync::oneshot::Sender<Result<u8, String>> },
    Said { seat: u8, said: Said },
    /// A file has come into the media store.
    File(String),
    Way { seat: u8, way: Way },
    Left(u8),
    Close,
}

struct Member {
    person: Person,
    out: Outbox,
    /// Where they were last, for those who come in later.
    cursor: Option<Cursor>,
}

pub struct Room {
    doc: Element,
    /// The project as `doc` was last read: it says which clips a change moved.
    project: Project,
    /// The state of each plugin, by its device, and the number it was told with.
    states: BTreeMap<u64, State>,
    members: Vec<Member>,
    /// Who brought each media, to ask for its file.
    brought: HashMap<String, u8>,
    /// Who waits for a media's file.
    waiting: HashMap<String, BTreeSet<u8>>,
    /// The project's name.
    name: String,
    /// The host takes reports of what went wrong.
    reports: bool,
    /// The seat given last: one is given again only once the others have been, as whoever had it may
    /// come back.
    last: u8,
    /// Who had each seat last.
    seats: HashMap<u8, EndpointId>,
}

impl Room {
    /// A room with `project` in it, whose plugins are in the states it has.
    pub fn new(project: &Project, name: String, reports: bool) -> Self {
        let states = states_of(project).into_iter().map(|s| (s.device, s)).collect();
        let doc = shared(document(project, &Selection::default(), false));
        Self { doc, project: project.clone(), states, members: Vec::new(), brought: HashMap::new(), waiting: HashMap::new(), name, reports, last: 0, seats: HashMap::new() }
    }

    /// Starts it on a thread of its own, which ends once it is closed.
    pub fn start(mut self) -> Sender<Input> {
        let (tx, rx): (_, Receiver<Input>) = channel();
        let run = move || {
            // The first seat's ids are for what the room puts right.
            ids::take_seat(Some(0));
            while let Ok(input) = rx.recv() {
                if !self.take(input) {
                    return;
                }
            }
        };
        std::thread::Builder::new().name("room".into()).spawn(run).expect("a thread for the room");
        tx
    }

    /// Deals with one thing that happened; false when that was the end of it.
    pub fn take(&mut self, input: Input) -> bool {
        match input {
            Input::Join { key, name, system, out, seat } => {
                let joined = self.join(key, name, system, out);
                let _ = seat.send(joined);
            }
            Input::Said { seat, said } => self.hear(seat, said),
            Input::File(id) => {
                let waiting = self.waiting.remove(&id).unwrap_or_default();
                for m in self.members.iter().filter(|m| m.person.seat == HOST || waiting.contains(&m.person.seat)) {
                    (m.out)(Out::File(id.clone()));
                }
            }
            Input::Way { seat, way } => {
                if let Some(m) = self.members.iter_mut().find(|m| m.person.seat == seat) {
                    m.person.way = Some(way);
                    self.tell_people();
                }
            }
            Input::Left(seat) => self.remove(seat),
            Input::Close => {
                for m in self.members.iter().filter(|m| m.person.seat != HOST) {
                    (m.out)(Out::Close(format!("{} stopped sharing the project", self.host_name())));
                }
                return false;
            }
        }
        true
    }

    fn host_name(&self) -> &str {
        self.members.iter().find(|m| m.person.seat == HOST).map_or("The host", |m| &m.person.name)
    }

    fn join(&mut self, key: Option<EndpointId>, name: String, system: String, out: Outbox) -> Result<u8, String> {
        let taken = |seat: u8| self.members.iter().any(|m| m.person.seat == seat);
        let places = PLACES as u8;
        // Whoever is back after their connection was lost has the seat they had, so their colour too.
        let had = self.seats.iter().find(|(seat, k)| Some(**k) == key && !taken(**seat)).map(|(seat, _)| *seat);
        let seat = match had {
            Some(seat) => seat,
            None => {
                let next = (0..places).map(|k| (self.last + k) % places + 1).find(|s| !taken(*s)).ok_or_else(|| format!("{places} people are in this session already, as many as fit"))?;
                self.last = next;
                next
            }
        };
        self.seats.remove(&seat);
        self.seats.extend(key.map(|key| (seat, key)));
        let name = self.free_name(&name, seat);
        let welcome = Welcome {
            seat,
            project: self.name.clone(),
            doc: self.doc.clone(),
            next_id: self.project.next_id(),
            states: self.states.values().cloned().collect(),
            reports: self.reports,
        };
        out(Out::Told(Told::Welcome(Box::new(welcome)).into()));
        let cursors: Vec<Told> = self.members.iter().filter_map(|m| Some(Told::Cursor { seat: m.person.seat, cursor: m.cursor? })).collect();
        self.members.push(Member { person: Person { seat, name, system, way: None }, out, cursor: None });
        self.tell_people();
        for cursor in cursors {
            self.tell(cursor, |s| s == seat);
        }
        Ok(seat)
    }

    /// `name` as it goes into the list of people: short, and another's with a number after it.
    fn free_name(&self, name: &str, seat: u8) -> String {
        let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
        let name = match name.trim() {
            "" if seat == HOST => "Host",
            "" => "Guest",
            name => name,
        };
        let taken = |name: &str| self.members.iter().any(|m| m.person.name == name);
        std::iter::once(name.to_string()).chain((2..).map(|n| format!("{name} {n}"))).find(|n| !taken(n)).expect("some number is free")
    }

    fn tell_people(&self) {
        let people: Vec<Person> = self.members.iter().map(|m| m.person.clone()).collect();
        self.tell(Told::People(people), |_| true);
    }

    fn tell(&self, told: Told, to: impl Fn(u8) -> bool) {
        let told = Arc::new(told);
        for m in self.members.iter().filter(|m| to(m.person.seat)) {
            (m.out)(Out::Told(told.clone()));
        }
    }

    fn remove(&mut self, seat: u8) {
        self.members.retain(|m| m.person.seat != seat);
        self.waiting.retain(|_, who| {
            who.remove(&seat);
            !who.is_empty()
        });
        self.tell_people();
    }

    fn hear(&mut self, seat: u8, said: Said) {
        match said {
            Said::Change { ops, label } => {
                let ops = shareable(ops);
                match self.change(&ops) {
                    Ok(fixes) => {
                        self.bring(seat, &ops);
                        let all: Vec<Op> = ops.into_iter().chain(fixes.iter().cloned()).collect();
                        self.tell(Told::Taken(fixes), |s| s == seat);
                        self.tell(Told::Change { by: seat, ops: all, label }, |s| s != seat);
                    }
                    Err(why) => self.tell(Told::Refused(why), |s| s == seat),
                }
            }
            Said::State(State { device, state, .. }) => {
                // Numbered as they come in, so one that is overtaken on its way isn't taken for news.
                let number = self.states.get(&device).map_or(1, |s| s.number + 1);
                let state = State { device, number, state };
                self.states.insert(device, state.clone());
                self.tell(Told::State(state), |s| s != seat);
            }
            Said::Want(media) => {
                for id in media {
                    if media_store::resolve(&id).is_some() {
                        self.members.iter().filter(|m| m.person.seat == seat).for_each(|m| {
                            (m.out)(Out::File(id.clone()));
                        });
                    } else {
                        self.waiting.entry(id.clone()).or_default().insert(seat);
                        self.ask_for(&id, seat);
                    }
                }
            }
            Said::Cursor(cursor) => {
                if let Some(m) = self.members.iter_mut().find(|m| m.person.seat == seat) {
                    m.cursor = Some(cursor);
                    self.tell(Told::Cursor { seat, cursor }, |s| s != seat);
                }
            }
            Said::Report(report) => {
                let Some(from) = self.members.iter().find(|m| m.person.seat == seat).map(|m| m.person.clone()) else { return };
                if let Some(host) = self.members.iter().find(|m| m.person.seat == HOST).filter(|_| self.reports) {
                    (host.out)(Out::Report(from, report));
                }
            }
            Said::Remove(who) if seat == HOST && who != HOST => {
                if let Some(m) = self.members.iter().find(|m| m.person.seat == who) {
                    (m.out)(Out::Close(format!("{} removed you from the session", self.host_name())));
                }
                self.remove(who);
            }
            Said::Reported { seat: who, result } if seat == HOST => self.tell(Told::Reported(result), |s| s == who),
            Said::Tell { seat: who, title, text } if seat == HOST => self.tell(Told::Notice { title, text }, |s| s == who),
            Said::Remove(_) | Said::Reported { .. } | Said::Tell { .. } => {}
        }
    }

    /// Makes `ops`, and gives what is put right after them: what each person did was fine where they
    /// did it, but may not go together with what others did meanwhile. Refuses what makes it no
    /// project any more.
    fn change(&mut self, ops: &[Op]) -> Result<Vec<Op>, String> {
        let mut doc = self.doc.clone();
        apply(&mut doc, ops);
        let (mut project, _) = read_document(&doc)?;
        project.reserve_ids(self.project.next_id());
        // Two clips put in one place at the same time: the one that came last stays whole, as when
        // one person puts it over another.
        let moved = moved(&self.project, &project);
        if !moved.is_empty() {
            project.settle(&moved);
        }
        let fixes = diff(doc.clone(), &shared(document(&project, &Selection::default(), false)), personal);
        apply(&mut doc, &fixes);
        self.doc = doc;
        self.project = project;
        Ok(fixes)
    }

    /// Notes whose media came with `ops`, and asks for the files that aren't here.
    fn bring(&mut self, seat: u8, ops: &[Op]) {
        for op in ops {
            let media = match op {
                Op::Insert { element, .. } => media_in(element),
                Op::Set { key, new: Some(id), .. } if key == "media" => vec![id.clone()],
                _ => continue,
            };
            for id in media {
                self.brought.entry(id.clone()).or_insert(seat);
                if seat != HOST && media_store::resolve(&id).is_none() && !self.waiting.contains_key(&id) {
                    self.waiting.insert(id.clone(), BTreeSet::new());
                    self.ask_for(&id, HOST);
                }
            }
        }
    }

    /// Asks whoever brought the media `id` for its file, for `seat`; everyone else when they aren't
    /// there any more.
    fn ask_for(&self, id: &str, seat: u8) {
        let there = |s: &u8| *s != HOST && *s != seat && self.members.iter().any(|m| m.person.seat == *s);
        let bringer = self.brought.get(id).copied().filter(there);
        self.tell(Told::Want(vec![id.to_string()]), |s| bringer.map_or(there(&s), |b| b == s));
    }

    #[cfg(test)]
    pub fn doc(&self) -> &Element {
        &self.doc
    }
}

/// The states `project` has its plugins in, as a room starts with them.
pub fn states_of(project: &Project) -> Vec<State> {
    let devices = project.tracks.iter().chain(std::iter::once(&project.master)).flat_map(|t| &t.devices);
    devices.filter_map(|d| Some(State { device: d.id.0, number: 0, state: d.plugin.as_ref()?.state.as_ref()?.to_vec().into() })).collect()
}

/// The clips that are somewhere else in `after` than in `before`, or new.
fn moved(before: &Project, after: &Project) -> Vec<Uid> {
    let places = |p: &Project| -> HashMap<Uid, (Uid, f64, f64)> { p.tracks.iter().flat_map(|t| t.clips.iter().map(|c| (c.id, (t.id, c.start, c.end())))).collect() };
    let was = places(before);
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    places(after).into_iter().filter(|(id, p)| was.get(id).is_none_or(|w| w.0 != p.0 || !near(w.1, p.1) || !near(w.2, p.2))).map(|(id, _)| id).collect()
}
