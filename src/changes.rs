//! What differs between two versions of a project's XML, as a list of changes. A change names what
//! it is about by its id, or by what else tells it from the others beside it, never by its place in
//! a list: so it is also made in a version that has changed meanwhile, as when a step is taken back
//! after someone else's edits, or an edit goes to everyone a project is shared with. One that no
//! longer finds what it is about does nothing.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::file::xml::Element;

/// The keys leading from the root's children down to an element (see `name`).
pub type Path = Vec<String>;

/// Where an element is among the others of its parent: the keys of those around it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// None for the first.
    pub after: Option<String>,
    /// None for the last.
    pub before: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Op {
    /// Attribute `key` of the element at `path`.
    Set { path: Path, key: String, old: Option<String>, new: Option<String> },
    /// A new child `key` of the element at `path`.
    Insert { path: Path, key: String, place: Place, element: Element },
    Remove { path: Path, key: String, place: Place, element: Element },
    /// The child `key` of the element at `path` goes to `to`, the same element or another.
    Move { path: Path, key: String, place: Place, to: Path, to_place: Place },
}

impl Op {
    /// The change that takes this one back.
    pub fn inverse(&self) -> Op {
        match self.clone() {
            Op::Set { path, key, old, new } => Op::Set { path, key, old: new, new: old },
            Op::Insert { path, key, place, element } => Op::Remove { path, key, place, element },
            Op::Remove { path, key, place, element } => Op::Insert { path, key, place, element },
            Op::Move { path, key, place, to, to_place } => Op::Move { path: to, key, place: to_place, to: path, to_place: place },
        }
    }

    /// As a history keeps it.
    pub fn to_element(&self) -> Element {
        let beside = |el: Element, place: &Place| el.attr_opt("after", place.after.as_ref()).attr_opt("before", place.before.as_ref());
        match self {
            Op::Set { path, key, old, new } => Element::new("set").attr("path", path.join("/")).attr("key", key).attr_opt("old", old.as_ref()).attr_opt("new", new.as_ref()),
            Op::Insert { path, key, place, element } => beside(Element::new("insert").attr("path", path.join("/")).attr("key", key), place).child(element.clone()),
            Op::Remove { path, key, place, element } => beside(Element::new("remove").attr("path", path.join("/")).attr("key", key), place).child(element.clone()),
            Op::Move { path, key, place, to, to_place } => beside(Element::new("move").attr("path", path.join("/")).attr("key", key), place)
                .attr("to", to.join("/"))
                .attr_opt("toAfter", to_place.after.as_ref())
                .attr_opt("toBefore", to_place.before.as_ref()),
        }
    }

    pub fn from_element(el: &Element) -> Result<Self, String> {
        let path = |key: &str| -> Path { el.get(key).unwrap_or_default().split('/').filter(|k| !k.is_empty()).map(String::from).collect() };
        let text = |key: &str| el.get(key).map(String::from);
        let key = el.req("key")?.to_string();
        let place = Place { after: text("after"), before: text("before") };
        let element = || el.children.first().cloned().ok_or("a history step without what it was about");
        Ok(match el.name.as_str() {
            "set" => Op::Set { path: path("path"), key, old: text("old"), new: text("new") },
            "insert" => Op::Insert { path: path("path"), key, place, element: element()? },
            "remove" => Op::Remove { path: path("path"), key, place, element: element()? },
            "move" => Op::Move { path: path("path"), key, place, to: path("to"), to_place: Place { after: text("toAfter"), before: text("toBefore") } },
            other => return Err(format!("unknown history step {other}")),
        })
    }

    pub fn path(&self) -> &[String] {
        match self {
            Op::Set { path, .. } | Op::Insert { path, .. } | Op::Remove { path, .. } | Op::Move { path, .. } => path,
        }
    }

    /// The kind of element it is about.
    pub fn kind(&self) -> &str {
        match self {
            Op::Set { path, .. } => path.last().map_or("", |key| kind(key)),
            Op::Insert { key, .. } | Op::Remove { key, .. } | Op::Move { key, .. } => kind(key),
        }
    }
}

impl std::fmt::Display for Op {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Op::Set { path, key, old, new } => write!(f, "set {} {key}: {} -> {}", path.join("/"), old.as_deref().unwrap_or("-"), new.as_deref().unwrap_or("-")),
            Op::Insert { path, key, .. } => write!(f, "insert {}/{key}", path.join("/")),
            Op::Remove { path, key, .. } => write!(f, "remove {}/{key}", path.join("/")),
            Op::Move { path, key, to, .. } => write!(f, "move {}/{key} to {}", path.join("/"), to.join("/")),
        }
    }
}

/// What a change does where someone else has been meanwhile.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rule {
    /// It goes over what is there: the last one counts.
    Overwrite,
    /// It leaves alone what is no longer as it left it, as a step taken back does.
    Yield,
}

/// The kind of element a key names.
fn kind(key: &str) -> &str {
    &key[..key.find(['#', ':', '@']).unwrap_or(key.len())]
}

/// As part of a key: without the characters that mean something in one.
fn escape(value: &str) -> Cow<'_, str> {
    if value.contains(['%', '/', '@']) {
        Cow::Owned(value.replace('%', "%25").replace('/', "%2F").replace('@', "%40"))
    } else {
        Cow::Borrowed(value)
    }
}

/// FNV-1a over everything in an element.
fn content(el: &Element, hash: u64) -> u64 {
    let eat = |hash: u64, text: &str| text.bytes().chain([0]).fold(hash, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    let hash = el.attrs.iter().fold(eat(hash, &el.name), |h, (k, v)| eat(eat(h, k), v));
    el.children.iter().fold(hash, |h, c| content(c, h))
}

/// What an element goes by among the others of its parent: its id, or what else tells it from
/// them, as a point's beat does. One of which that changes is another one.
fn name(el: &Element) -> String {
    if let Some(id) = el.get("id") {
        return format!("{}#{}", el.name, escape(id));
    }
    let by = |attr: &str| format!("{}:{}", el.name, escape(el.get(attr).unwrap_or_default()));
    match el.name.as_str() {
        "point" | "frame" => by("beat"),
        "section" | "comp" => by("start"),
        "param" | "extra" => by("name"),
        "shape" => by("of"),
        "sample" => by("slot"),
        "row" => by("pad"),
        "drumPattern" => by("note"),
        "input" => by("clip"),
        "send" => by("to"),
        "lane" | "target" => {
            let of: Vec<&str> = ["target", "device", "to"].iter().filter_map(|k| el.get(k)).chain(el.get("paramId").or(el.get("param"))).collect();
            format!("{}:{}", el.name, escape(&of.join(" ")))
        }
        "stroke" => format!("stroke:{:016x}", content(el, 0xcbf2_9ce4_8422_2325)),
        other => other.to_string(),
    }
}

/// Whether `el` goes by `by`, without making its own name where its id says it.
fn goes_by(el: &Element, by: &str) -> bool {
    let Some(rest) = by.strip_prefix(el.name.as_str()) else { return false };
    match rest.strip_prefix('#') {
        Some(id) if !id.contains('%') => el.get("id") == Some(id),
        _ => name(el) == by,
    }
}

/// The key of the `nth` child (from 0) going by `name`.
fn numbered(name: String, nth: usize) -> String {
    if nth == 0 { name } else { format!("{name}@{nth}") }
}

/// The name in a key, and which of those going by it the key is for.
fn split(key: &str) -> (&str, usize) {
    key.rsplit_once('@').map_or((key, 0), |(name, nth)| (name, nth.parse().unwrap_or(0)))
}

fn keys(children: &[Element]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    children
        .iter()
        .map(|c| {
            let name = name(c);
            let nth = seen.entry(name.clone()).or_insert(0);
            *nth += 1;
            numbered(name, *nth - 1)
        })
        .collect()
}

fn scan(children: &[Element], key: &str) -> Option<usize> {
    let (name, nth) = split(key);
    children.iter().enumerate().filter(|(_, c)| goes_by(c, name)).nth(nth).map(|(i, _)| i)
}

/// The element at `path` under `root`.
pub fn find<'a>(root: &'a Element, path: &[String]) -> Option<&'a Element> {
    path.iter().try_fold(root, |el, key| scan(&el.children, key).map(|i| &el.children[i]))
}

fn set_attr(el: &mut Element, key: &str, value: Option<&str>) {
    match (el.attrs.iter().position(|(k, _)| k == key), value) {
        (Some(i), Some(v)) => el.attrs[i].1 = v.to_string(),
        (Some(i), None) => {
            el.attrs.remove(i);
        }
        (None, Some(v)) => el.attrs.push((key.to_string(), v.to_string())),
        (None, None) => {}
    }
}

/// Whether a key names something whose id no other has anywhere in the project, so it is found
/// again when it goes to another parent.
fn travels(key: &str) -> bool {
    matches!(kind(key), "clip" | "device")
}

/// The lists of a track that hold what travels.
const CARRYING: [&str; 2] = ["clips", "devices"];

/// The keys of what travels along with `el`: itself, or what is on it.
fn carried(el: &Element) -> impl Iterator<Item = String> + '_ {
    let on_it = el.children.iter().filter(|c| el.name == "track" && CARRYING.contains(&c.name.as_str())).flat_map(|list| list.children.iter().map(name));
    travels(&el.name).then(|| name(el)).into_iter().chain(on_it)
}

/// The lists in a project that hold what travels, by path.
fn homes(root: &Element) -> Vec<Path> {
    let Some(project) = root.find("project") else { return Vec::new() };
    let mut out = Vec::new();
    let mut add = |at: Vec<String>| out.extend(CARRYING.map(|list| at.iter().cloned().chain([list.to_string()]).collect()));
    for track in project.nested("tracks", "track") {
        add(vec!["project".into(), "tracks".into(), name(track)]);
    }
    if let Some(master) = project.find("master") {
        add(vec!["project".into(), name(master)]);
    }
    out
}

/// What others can put something of theirs in, so it isn't taken away with that in it.
const HOLDING: [&str; 3] = ["track", "clip", "frame"];

/// What they put there.
const PUT_IN: [&str; 7] = ["clip", "device", "lane", "note", "take", "frame", "stroke"];

/// What goes again of what holds something of others', the rest being what that plays by: the
/// devices of a track, the slices and takes of a clip.
const TAKEN_OUT: [&str; 4] = ["clip", "note", "frame", "stroke"];

/// Whether something was put in `now` since it was `was`. What comes into a clip from one it is
/// linked with, by the `links` there are elsewhere, is in that one too.
fn put_in(now: &Element, was: Option<&Element>, links: &HashSet<&str>) -> bool {
    if now.name == "clip" && now.get("link").is_some_and(|l| links.contains(l)) {
        return false;
    }
    now.children.iter().zip(keys(&now.children)).any(|(child, key)| {
        let before = was.and_then(|was| scan(&was.children, &key).map(|i| &was.children[i]));
        match PUT_IN.contains(&child.name.as_str()) {
            true if before.is_none() => true,
            true => HOLDING.contains(&child.name.as_str()) && put_in(child, before, links),
            false => matches!(child.name.as_str(), "clips" | "devices" | "automation") && put_in(child, before, links),
        }
    })
}

/// What goes and comes again of `element`, the one `key` at `path`, where others put something in
/// it: each with the path to it, its key and its place.
fn contents<'e>(path: &[String], key: &str, element: &'e Element) -> Vec<(Path, String, &'e Element, Place)> {
    let path: Path = path.iter().cloned().chain([key.to_string()]).collect();
    let keys = keys(&element.children);
    let mut out = Vec::new();
    for (i, (child, key)) in element.children.iter().zip(&keys).enumerate() {
        if child.name == "clips" {
            out.extend(contents(&path, key, child));
        } else if TAKEN_OUT.contains(&child.name.as_str()) {
            let place = Place { after: i.checked_sub(1).map(|i| keys[i].clone()), before: keys.get(i + 1).cloned() };
            out.push((path.clone(), key.clone(), child, place));
        }
    }
    out
}

/// An element whose children are being looked up and changed, on the way to or at the one a
/// change is about.
struct Spot {
    /// Its key and its index among its parent's children.
    key: String,
    index: usize,
    /// How many of its children go by each name, counted from the second look on.
    names: Option<HashMap<String, usize>>,
    looked: bool,
    /// Where the last one was: the next is mostly beside it.
    near: usize,
}

impl Spot {
    fn new(key: String, index: usize) -> Self {
        Self { key, index, names: None, looked: false, near: 0 }
    }

    fn find(&mut self, children: &[Element], key: &str) -> Option<usize> {
        let (by, nth) = split(key);
        let found = if !std::mem::replace(&mut self.looked, true) {
            scan(children, key)
        } else {
            match self.names(children).get(by) {
                None => None,
                Some(1) if nth == 0 => {
                    let near = self.near.min(children.len());
                    (0..=children.len()).flat_map(|d| [near + d, near.wrapping_sub(d)]).filter(|i| *i < children.len()).find(|i| goes_by(&children[*i], by))
                }
                Some(_) => scan(children, key),
            }
        }?;
        self.near = found;
        Some(found)
    }

    fn names(&mut self, children: &[Element]) -> &mut HashMap<String, usize> {
        self.names.get_or_insert_with(|| {
            let mut names = HashMap::new();
            for c in children {
                *names.entry(name(c)).or_insert(0) += 1;
            }
            names
        })
    }

    fn key(&mut self, children: &[Element], i: usize) -> String {
        let by = name(&children[i]);
        let nth = if self.names(children).get(&by).is_some_and(|n| *n > 1) { children[..i].iter().filter(|c| goes_by(c, &by)).count() } else { 0 };
        numbered(by, nth)
    }

    fn place(&mut self, children: &[Element], i: usize) -> Place {
        Place {
            after: i.checked_sub(1).map(|i| self.key(children, i)),
            before: (i + 1 < children.len()).then(|| self.key(children, i + 1)),
        }
    }

    /// Where something at `place` goes among `children`: beside what it was beside, if that is
    /// still there.
    fn index(&mut self, children: &[Element], place: &Place) -> usize {
        if let Some(i) = place.after.as_deref().and_then(|k| self.find(children, k)) {
            return i + 1;
        }
        if let Some(i) = place.before.as_deref().and_then(|k| self.find(children, k)) {
            return i;
        }
        if place.after.is_none() { 0 } else { children.len() }
    }

    fn insert(&mut self, children: &mut Vec<Element>, i: usize, element: Element) {
        *self.names(children).entry(name(&element)).or_insert(0) += 1;
        children.insert(i, element);
        self.near = i;
    }

    fn take(&mut self, children: &mut Vec<Element>, i: usize) -> Element {
        let by = name(&children[i]);
        let names = self.names(children);
        match names.get_mut(&by) {
            Some(n) if *n > 1 => *n -= 1,
            _ => {
                names.remove(&by);
            }
        }
        self.near = i;
        children.remove(i)
    }
}

/// A document being changed.
struct Editor<'a> {
    root: &'a mut Element,
    /// From the root down to the element whose children were last looked up, so a run of changes
    /// in one place needn't start over.
    spots: Vec<Spot>,
    /// The clips and devices there are, from the first one put in on: none may be there twice.
    travelling: Option<HashSet<String>>,
}

impl<'a> Editor<'a> {
    fn new(root: &'a mut Element) -> Self {
        Self { root, spots: vec![Spot::new(String::new(), 0)], travelling: None }
    }

    /// The children of the element at `path`, and how to find them. None when it isn't there.
    fn children(&mut self, path: &[String]) -> Option<(&mut Vec<Element>, &mut Spot)> {
        let known = self.spots[1..].iter().zip(path).take_while(|(spot, key)| spot.key == **key).count();
        self.spots.truncate(known + 1);
        let mut el = self.spots[1..].iter().fold(&mut *self.root, |el, spot| &mut el.children[spot.index]);
        for key in &path[known..] {
            let i = self.spots.last_mut()?.find(&el.children, key)?;
            self.spots.push(Spot::new(key.clone(), i));
            el = &mut el.children[i];
        }
        Some((&mut el.children, self.spots.last_mut()?))
    }

    /// Makes a change, and gives it as it was made: with what was there before, and where. None
    /// when there was nothing to do.
    fn apply(&mut self, op: &Op, rule: Rule) -> Option<Op> {
        match op {
            Op::Set { path, key, old, new } => self.set(path, key, old.as_deref(), new.as_deref(), rule),
            Op::Insert { path, key, place, element } => self.insert(path, key, place, element, rule),
            Op::Remove { path, key, .. } => {
                let (children, spot) = self.children(path)?;
                let i = spot.find(children, key)?;
                let place = spot.place(children, i);
                let element = spot.take(children, i);
                if let Some(travelling) = &mut self.travelling {
                    carried(&element).for_each(|key| {
                        travelling.remove(&key);
                    });
                }
                Some(Op::Remove { path: path.clone(), key: key.clone(), place, element })
            }
            Op::Move { path, key, to, to_place, .. } => self.take_to(path, key, to, to_place, rule),
        }
    }

    /// Takes away what was put in as `element`. With something in it that others put there since,
    /// it stays for that, and only what it came with goes. Gives the change, with `element` as it
    /// came where it stayed: made again, that puts back what went.
    fn take_back(&mut self, path: &[String], key: &str, element: &Element) -> Option<Op> {
        let whole = Op::Remove { path: path.to_vec(), key: key.into(), place: Place::default(), element: element.clone() };
        if !HOLDING.contains(&kind(key)) || !self.holds_more(path, key, element) {
            return self.apply(&whole, Rule::Yield);
        }
        for (path, key, child, _) in contents(path, key, element).into_iter().rev() {
            self.take_back(&path, &key, child);
        }
        let (children, spot) = self.children(path)?;
        let i = spot.find(children, key)?;
        let place = spot.place(children, i);
        Some(Op::Remove { path: path.to_vec(), key: key.into(), place, element: element.clone() })
    }

    /// Puts back into the element `key` at `path` what it came with as `element` and lacks.
    fn put_back(&mut self, path: &[String], key: &str, element: &Element) {
        for (path, key, child, place) in contents(path, key, element) {
            self.insert(&path, &key, &place, child, Rule::Yield);
        }
    }

    /// Takes the frame at `path` away if there is nothing in it.
    fn drop_blank(&mut self, path: &[String]) -> Option<Op> {
        let (key, parent) = path.split_last().filter(|(key, _)| kind(key) == "frame")?;
        let blank = self.children(path)?.0.is_empty();
        let op = Op::Remove { path: parent.to_vec(), key: key.clone(), place: Place::default(), element: Element::new("frame") };
        blank.then(|| self.apply(&op, Rule::Yield))?
    }

    /// Whether others put something in the element `key` at `path` since it was put in as `element`.
    fn holds_more(&self, path: &[String], key: &str, element: &Element) -> bool {
        let root = &*self.root;
        let Some(now) = find(root, path).and_then(|el| scan(&el.children, key).map(|i| &el.children[i])) else { return false };
        if now == element {
            return false;
        }
        let within: HashSet<String> = if now.name == "clip" { [name(now)].into() } else { carried(now).collect() };
        let clips = homes(root).into_iter().filter_map(|home| find(root, &home)).flat_map(|list| &list.children);
        let links = clips.filter(|c| c.name == "clip" && !within.contains(&name(c))).filter_map(|c| c.get("link")).collect();
        put_in(now, Some(element), &links)
    }

    fn set(&mut self, path: &[String], key: &str, old: Option<&str>, new: Option<&str>, rule: Rule) -> Option<Op> {
        let (last, parent) = path.split_last()?;
        let (children, spot) = self.children(parent)?;
        let i = spot.find(children, last)?;
        let current = children[i].get(key).map(str::to_string);
        // What is selected here is nobody else's to change.
        let theirs = rule == Rule::Yield && current.as_deref() != old && path[0] != "selection";
        if theirs || current.as_deref() == new {
            return None;
        }
        set_attr(&mut children[i], key, new);
        Some(Op::Set { path: path.to_vec(), key: key.into(), old: current, new: new.map(str::to_string) })
    }

    fn insert(&mut self, path: &[String], key: &str, place: &Place, element: &Element, rule: Rule) -> Option<Op> {
        let (children, spot) = self.children(path)?;
        let there = spot.find(children, key);
        // Two people made the same: a lane for one parameter, a point at one beat.
        if let Some(i) = there.filter(|_| rule == Rule::Yield) {
            if !HOLDING.contains(&kind(key)) {
                return None;
            }
            // Others put something in it, or made it too: what this one had goes in with that.
            let place = spot.place(children, i);
            self.put_back(path, key, element);
            return Some(Op::Insert { path: path.to_vec(), key: key.into(), place, element: element.clone() });
        }
        let here: HashSet<String> = there.map_or(HashSet::new(), |i| carried(&children[i]).collect());
        let element = self.without_what_is_elsewhere(element, &here)?;
        let (children, spot) = self.children(path)?;
        if let Some(i) = there {
            let place = spot.place(children, i);
            merge(&mut children[i], &element);
            return Some(Op::Insert { path: path.to_vec(), key: key.into(), place, element });
        }
        let i = spot.index(children, place);
        spot.insert(children, i, element.clone());
        Some(Op::Insert { path: path.to_vec(), key: spot.key(children, i), place: spot.place(children, i), element })
    }

    /// `el`, which is put in where `here` is, without the clips and devices that are somewhere else:
    /// someone took them there since it was taken out. None if it is one of them.
    fn without_what_is_elsewhere(&mut self, el: &Element, here: &HashSet<String>) -> Option<Element> {
        let mut el = el.clone();
        if el.name != "track" && !travels(&el.name) {
            return Some(el);
        }
        let root = &*self.root;
        let there = self.travelling.get_or_insert_with(|| homes(root).iter().filter_map(|home| find(root, home)).flat_map(|list| list.children.iter().map(name)).collect());
        if travels(&el.name) {
            return (there.insert(name(&el)) || here.contains(&name(&el))).then_some(el);
        }
        for list in el.children.iter_mut().filter(|c| CARRYING.contains(&c.name.as_str())) {
            list.children.retain(|c| there.insert(name(c)) || here.contains(&name(c)));
        }
        Some(el)
    }

    fn take_to(&mut self, path: &[String], key: &str, to: &[String], to_place: &Place, rule: Rule) -> Option<Op> {
        self.children(to)?;
        let here = self.children(path).is_some_and(|(children, spot)| spot.find(children, key).is_some());
        // Someone else has taken it somewhere else: the last one counts.
        let from = match here {
            true => path.to_vec(),
            false if rule == Rule::Overwrite && travels(key) => homes(self.root).into_iter().find(|home| find(self.root, home).is_some_and(|el| scan(&el.children, key).is_some()))?,
            false => return None,
        };
        let (children, spot) = self.children(&from)?;
        let i = spot.find(children, key)?;
        let place = spot.place(children, i);
        let element = spot.take(children, i);
        let (children, spot) = self.children(to)?;
        let i = spot.index(children, to_place);
        spot.insert(children, i, element);
        let to_place = spot.place(children, i);
        (from != to || place != to_place).then(|| Op::Move { path: from, key: key.into(), place, to: to.to_vec(), to_place })
    }
}

/// Puts what is in `from` over what is in `into`, which goes by the same name.
fn merge(into: &mut Element, from: &Element) {
    for (k, v) in &from.attrs {
        set_attr(into, k, Some(v));
    }
    for (child, key) in from.children.iter().zip(keys(&from.children)) {
        match scan(&into.children, &key) {
            Some(i) => merge(&mut into.children[i], child),
            None => into.children.push(child.clone()),
        }
    }
}

/// Makes `ops` in `doc`, over whatever is there.
pub fn apply(doc: &mut Element, ops: &[Op]) {
    let mut editor = Editor::new(doc);
    for op in ops {
        editor.apply(op, Rule::Overwrite);
    }
}

/// Takes `ops` back in `doc`, but for what others have changed since, or put into what they made.
/// Gives them as they can be
/// made again.
pub fn undo(doc: &mut Element, ops: &[Op]) -> Vec<Op> {
    let mut editor = Editor::new(doc);
    let mut done = Vec::new();
    for op in ops.iter().rev() {
        let back = match op {
            Op::Insert { path, key, element, .. } => editor.take_back(path, key, element),
            _ => editor.apply(&op.inverse(), Rule::Yield),
        };
        let Some(back) = back else { continue };
        done.push(back.inverse());
        // The last stroke of a frame that others drew in first, and took theirs back.
        if let Op::Insert { path, place, .. } = op
            && *place != Place::default()
        {
            done.extend(editor.drop_blank(path).map(|op| op.inverse()));
        }
    }
    done.reverse();
    done
}

/// Makes `ops` again in `doc`, but for what others have changed since. Gives them as they can be
/// taken back.
pub fn redo(doc: &mut Element, ops: &[Op]) -> Vec<Op> {
    let mut editor = Editor::new(doc);
    ops.iter().filter_map(|op| editor.apply(op, Rule::Yield)).collect()
}

/// What a comparison leaves out: an attribute of a kind of element, or (None) the whole element.
pub type Ignore = fn(kind: &str, attr: Option<&str>) -> bool;

/// What makes `b` out of `a`.
pub fn diff(mut a: Element, b: &Element, ignore: Ignore) -> Vec<Op> {
    turn(&mut a, b, ignore)
}

/// Makes `a` what `b` is, and says what did it.
pub fn turn(a: &mut Element, b: &Element, ignore: Ignore) -> Vec<Op> {
    let places = homes(a)
        .into_iter()
        .flat_map(|home| {
            let children = find(a, &home).map_or(Vec::new(), |el| el.children.iter().map(name).collect());
            children.into_iter().map(move |key| (key, home.clone()))
        })
        .collect();
    let stay = homes(b).iter().filter_map(|home| find(b, home)).flat_map(|el| el.children.iter().map(name)).collect();
    let mut differ = Differ { editor: Editor::new(a), ops: Vec::new(), places, stay, gone: Vec::new(), ignore };
    differ.children(&mut Vec::new(), b);
    // What was on a track that goes has been taken from it by now, where it stays.
    for (path, key) in std::mem::take(&mut differ.gone) {
        differ.remove(path, key);
    }
    let ops = differ.ops;
    #[cfg(test)]
    assert!(same(a, b, ignore), "the changes make the one out of the other");
    ops
}

/// Whether two versions have the same in them, however their attributes are ordered.
#[cfg(test)]
pub fn same(a: &Element, b: &Element, ignore: Ignore) -> bool {
    let attrs = |a: &Element, b: &Element| a.attrs.iter().all(|(k, v)| b.get(k) == Some(v) || ignore(&a.name, Some(k)));
    let kept = |el: &Element| -> Vec<usize> { (0..el.children.len()).filter(|i| !ignore(&el.children[*i].name, None)).collect() };
    let (x, y) = (kept(a), kept(b));
    a.name == b.name && attrs(a, b) && attrs(b, a) && x.len() == y.len() && x.iter().zip(&y).all(|(i, j)| same(&a.children[*i], &b.children[*j], ignore))
}

struct Differ<'a> {
    /// What it was, changed along with every change found.
    editor: Editor<'a>,
    ops: Vec<Op>,
    /// Where what travels is now.
    places: HashMap<String, Path>,
    /// What travels and is still there in the end.
    stay: HashSet<String>,
    /// The tracks to remove once everything that leaves them has.
    gone: Vec<(Path, String)>,
    ignore: Ignore,
}

impl Differ<'_> {
    fn push(&mut self, op: Op) {
        self.ops.extend(self.editor.apply(&op, Rule::Overwrite));
    }

    fn remove(&mut self, path: Path, key: String) {
        self.push(Op::Remove { path, key, place: Place::default(), element: Element::new("") });
    }

    fn key(&mut self, path: &[String], i: usize) -> String {
        let (children, spot) = self.editor.children(path).expect("the element being compared is there");
        spot.key(children, i)
    }

    /// Makes the children of the element at `path` those of `b`, and what is in them.
    fn children(&mut self, path: &mut Path, b: &Element) {
        let ignore = self.ignore;
        let Some((children, _)) = self.editor.children(path) else { return };
        if *children == b.children {
            return;
        }
        // Which of `b`'s children each one here is: none for what goes, or goes elsewhere.
        let targets: Vec<usize> = (0..b.children.len()).filter(|i| !ignore(&b.children[*i].name, None)).collect();
        let target_keys = keys(&b.children);
        let by_key: HashMap<&str, usize> = targets.iter().map(|i| (target_keys[*i].as_str(), *i)).collect();
        let here = keys(children);
        let mut becomes: Vec<Option<usize>> = here.iter().map(|key| by_key.get(key.as_str()).copied()).collect();
        let at: HashMap<usize, usize> = becomes.iter().enumerate().filter_map(|(i, t)| Some(((*t)?, i))).collect();
        let still = in_order(&targets.iter().filter_map(|t| Some((*t, *at.get(t)?))).collect::<Vec<_>>());
        // Those of one name are told apart by their order alone: where one is out of it, all are
        // made anew.
        let anew: HashSet<&str> = becomes.iter().zip(&here).filter(|(t, _)| t.is_some_and(|t| !still.contains(&t))).map(|(_, key)| split(key).0).collect();
        let repeated: HashSet<&str> = here.iter().chain(&target_keys).filter(|key| split(key).1 > 0).map(|key| split(key).0).filter(|name| anew.contains(name)).collect();
        for (t, key) in becomes.iter_mut().zip(&here) {
            if repeated.contains(split(key).0) {
                *t = None;
            }
        }
        let leaving = |key: &str| travels(key) && self.stay.contains(key);
        let goes: Vec<bool> = children.iter().zip(&here).zip(&becomes).map(|((c, key), t)| t.is_none() && !leaving(key) && !ignore(&c.name, None)).collect();
        let tracks: Vec<bool> = children.iter().map(|c| c.name == "track").collect();
        // What goes does so first; a track once what stays of it has been taken out.
        let mut kept: Vec<Option<usize>> = Vec::with_capacity(becomes.len());
        for (i, target) in becomes.into_iter().enumerate() {
            if goes[i] && !tracks[i] {
                let key = self.key(path, kept.len());
                self.remove(path.clone(), key);
                continue;
            }
            if goes[i] {
                let key = self.key(path, kept.len());
                self.gone.push((path.clone(), key));
            }
            kept.push(target);
        }
        let mut before: Option<usize> = None;
        for &t in &targets {
            let child = &b.children[t];
            let next = before.map_or(0, |b| b + 1);
            let found = kept[next..].iter().position(|k| *k == Some(t)).map(|i| i + next).or_else(|| kept.iter().position(|k| *k == Some(t)));
            let at = match found {
                Some(i) if still.contains(&t) => i,
                Some(i) => {
                    let key = self.key(path, i);
                    let to_place = self.after(path, before);
                    self.push(Op::Move { path: path.clone(), key, place: Place::default(), to: path.clone(), to_place });
                    kept.remove(i);
                    let at = next - usize::from(i < next);
                    kept.insert(at, Some(t));
                    at
                }
                None => {
                    let key = name(child);
                    let place = self.after(path, before);
                    let home = travels(&key).then(|| self.places.insert(key.clone(), path.clone())).flatten();
                    self.push(match home {
                        Some(home) => Op::Move { path: home, key, place: Place::default(), to: path.clone(), to_place: place },
                        None => Op::Insert { path: path.clone(), key: target_keys[t].clone(), place, element: self.without_what_moves(child) },
                    });
                    kept.insert(next, Some(t));
                    next
                }
            };
            before = Some(at);
            self.attributes(path, at, child);
        }
        for (i, child) in kept.iter().enumerate().filter_map(|(i, t)| Some((i, &b.children[(*t)?]))) {
            if self.editor.children(path).is_some_and(|(children, _)| children[i].children == child.children) {
                continue;
            }
            let key = self.key(path, i);
            path.push(key);
            self.children(path, child);
            path.pop();
        }
    }

    /// The place after child `i` of the element at `path`; the first for none.
    fn after(&mut self, path: &[String], i: Option<usize>) -> Place {
        Place { after: i.map(|i| self.key(path, i)), before: None }
    }

    /// Makes the attributes of child `i` of the element at `path` those of `b`.
    fn attributes(&mut self, path: &[String], i: usize, b: &Element) {
        let ignore = self.ignore;
        let Some((children, _)) = self.editor.children(path) else { return };
        let a = &children[i];
        let changed = a.attrs.iter().filter(|(k, v)| b.get(k) != Some(v)).map(|(k, _)| (k.clone(), b.get(k).map(str::to_string)));
        let added = b.attrs.iter().filter(|(k, _)| a.get(k).is_none()).map(|(k, v)| (k.clone(), Some(v.clone())));
        let sets: Vec<(String, Option<String>)> = changed.chain(added).filter(|(k, _)| !ignore(&b.name, Some(k))).collect();
        if sets.is_empty() {
            return;
        }
        let path: Path = path.iter().cloned().chain([self.key(path, i)]).collect();
        for (key, new) in sets {
            self.push(Op::Set { path: path.clone(), key, old: None, new });
        }
    }

    /// `el` without what is somewhere already and will be taken into it.
    fn without_what_moves(&self, el: &Element) -> Element {
        let mut el = el.clone();
        if el.name == "track" {
            for list in &mut el.children {
                if CARRYING.contains(&list.name.as_str()) {
                    list.children.retain(|c| !self.places.contains_key(&name(c)));
                }
            }
        }
        el
    }
}

/// Which of `(target, where it is)`, listed in the order they are to be in, can stay where they
/// are: the longest run that is in order already.
fn in_order(items: &[(usize, usize)]) -> HashSet<usize> {
    let mut tails: Vec<usize> = Vec::new();
    let mut previous = vec![usize::MAX; items.len()];
    for (i, item) in items.iter().enumerate() {
        let at = tails.partition_point(|t| items[*t].1 < item.1);
        if at > 0 {
            previous[i] = tails[at - 1];
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut out = HashSet::new();
    let mut at = tails.last().copied().unwrap_or(usize::MAX);
    while at != usize::MAX {
        out.insert(items[at].0);
        at = previous[at];
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::file::{document, read_document};
    use crate::model::{AudioSource, AutomationPoint, ClipContent, ClipKind, Device, ModSource, Modulator, Note, Outlet, ParamTarget, Project, Uid, ids};
    use crate::session::Selection;

    pub fn nothing(_: &str, _: Option<&str>) -> bool {
        false
    }

    pub fn doc(project: &Project) -> Element {
        document(project, &Selection::default(), false)
    }

    /// Numbers that look random and are the same every time.
    pub struct Dice(pub u64);

    impl Dice {
        pub fn roll(&mut self, below: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as usize % below.max(1)
        }

        fn beat(&mut self) -> f64 {
            self.roll(64) as f64 / 4.0
        }
    }

    /// One of `all` or of what is in it, however deep.
    fn source(all: &[Outlet], dice: &mut Dice) -> Option<AudioSource> {
        let mut outlet = all.get(dice.roll(all.len()))?;
        while !outlet.within.is_empty() && dice.roll(3) > 0 {
            outlet = &outlet.within[dice.roll(outlet.within.len())];
        }
        Some(outlet.source)
    }

    /// One of the many things people do to a project, picked by the dice.
    pub fn edit(p: &mut Project, dice: &mut Dice) {
        let tracks = p.tracks.len();
        if tracks == 0 {
            p.add_track("First");
            return;
        }
        let t = dice.roll(tracks);
        let clips = p.tracks[t].clips.len();
        let devices = p.tracks[t].devices.len();
        match dice.roll(28) {
            0 => {
                let name = format!("Track {}", dice.roll(1000));
                p.add_track(name);
            }
            1 if tracks > 3 => {
                let id = p.tracks[t].id;
                p.remove_track(id);
            }
            2 => {
                let (ids, before) = (vec![p.tracks[t].id], p.tracks[dice.roll(tracks)].id);
                p.move_tracks(&ids, Some(before), None);
            }
            3 => p.tracks[t].name = format!("Name {}/{}@%", dice.roll(100), dice.roll(100)),
            4 => p.tracks[t].volume.value = dice.roll(100) as f32 / 100.0,
            5 | 6 => {
                let mut clip = p.new_clip(ClipKind::Midi, dice.beat(), 4.0);
                if let ClipContent::Midi(m) = &mut clip.content {
                    for _ in 0..dice.roll(6) {
                        m.add(Note::new(40 + dice.roll(40) as u8, dice.beat() / 4.0, 0.5, 0.7));
                    }
                }
                p.tracks[t].clips.push(clip);
            }
            7 if clips > 0 => {
                p.tracks[t].clips.remove(dice.roll(clips));
            }
            // To another track, along with a move in time.
            8 | 9 if clips > 0 => {
                let mut clip = p.tracks[t].clips.remove(dice.roll(clips));
                clip.start = dice.beat();
                let to = dice.roll(tracks);
                let at = dice.roll(p.tracks[to].clips.len() + 1);
                p.tracks[to].clips.insert(at, clip);
            }
            10..=12 if clips > 0 => {
                let c = dice.roll(clips);
                if let ClipContent::Midi(m) = &mut p.tracks[t].clips[c].content {
                    match (dice.roll(4), m.notes.len()) {
                        (0, n) if n > 0 => {
                            m.notes.remove(dice.roll(n));
                        }
                        (1, n) if n > 0 => {
                            let n = dice.roll(n);
                            m.notes[n].start = dice.beat() / 4.0;
                            m.notes[n].pitch = 40 + dice.roll(40) as u8;
                        }
                        (2, n) if n > 0 => {
                            let n = dice.roll(n);
                            m.notes[n].set_slide(0.25, dice.roll(12) as f32);
                        }
                        _ => {
                            m.add(Note::new(40 + dice.roll(40) as u8, dice.beat() / 4.0, 0.5, 0.7));
                        }
                    }
                }
            }
            13 | 14 => {
                let lane = p.tracks[t].ensure_lane(ParamTarget::Volume);
                let points = &mut p.tracks[t].automation[lane].points;
                match (dice.roll(3), points.len()) {
                    (0, n) if n > 0 => {
                        points.remove(dice.roll(n));
                    }
                    (1, n) if n > 0 => points[dice.roll(n)].beat = dice.beat(),
                    // Two at one beat are a jump.
                    _ => points.push(AutomationPoint::new(dice.beat(), dice.roll(100) as f32 / 100.0)),
                }
                crate::model::sort_points(points);
            }
            15 => {
                let id = p.new_id();
                let name = ["EQ", "Delay", "Reverb", "Polysynth", "Arpeggiator", "Sampler"][dice.roll(6)];
                p.tracks[t].insert_device(Device::create(name, id).unwrap());
            }
            16 if devices > 0 => {
                let id = p.tracks[t].devices[dice.roll(devices)].id;
                p.tracks[t].remove_device(id);
            }
            17 if devices > 1 => {
                let device = p.tracks[t].devices.remove(dice.roll(devices));
                p.tracks[t].devices.insert(dice.roll(devices), device);
            }
            18 if devices > 0 => {
                let d = &mut p.tracks[t].devices[dice.roll(devices)];
                if let Some(pattern) = d.pattern.as_mut().filter(|_| dice.roll(2) == 0) {
                    let step = &mut pattern.steps[dice.roll(8)];
                    (step.velocity, step.ratchet) = (1 + dice.roll(150) as u8, 1 + dice.roll(4) as u8);
                    pattern.length = 1 + dice.roll(32);
                } else if let n @ 1.. = d.params.len() {
                    d.params[dice.roll(n)].value = dice.roll(100) as f32 / 100.0;
                }
            }
            19 if devices > 0 => {
                let all = p.outlets();
                let d = &mut p.tracks[t].devices[dice.roll(devices)];
                match (dice.roll(3), d.modulators.len()) {
                    (0, n) if n > 0 => {
                        d.modulators.remove(dice.roll(n));
                    }
                    (1, n) if n > 0 => {
                        let m = &mut d.modulators[dice.roll(n)];
                        m.source = ModSource::Audio;
                        m.follow.from = if dice.roll(3) > 0 { source(&all, dice) } else { None };
                        let k = dice.roll(m.follow.params.len());
                        m.follow.params[k].value = dice.roll(100) as f32 / 100.0;
                    }
                    _ => {
                        d.add_modulator(Modulator::new(1.0 + dice.roll(8) as f64));
                    }
                }
            }
            20 => p.tempo = 60.0 + dice.roll(120) as f64,
            21 if p.returns().len() < 4 => {
                p.add_return(None);
            }
            // The returns send to one another too, which may go round between two people.
            22..=24 if !p.tracks[t].sends.is_empty() => {
                let k = dice.roll(p.tracks[t].sends.len());
                let send = &mut p.tracks[t].sends[k];
                match dice.roll(4) {
                    0 => send.pre = !send.pre,
                    1 => {
                        let target = ParamTarget::Send(send.to);
                        let lane = p.tracks[t].ensure_lane(target);
                        p.tracks[t].automation[lane].points = vec![AutomationPoint::new(dice.beat(), 0.5)];
                    }
                    _ => send.amount.value = dice.roll(3) as f32 / 2.0,
                }
            }
            25 => {
                let Some(sampler) = p.tracks[t].devices.iter_mut().find_map(|d| d.sampler.as_mut()) else { return };
                match (dice.roll(4), sampler.zones.len()) {
                    (0, n) if n > 0 => {
                        sampler.zones.remove(dice.roll(n));
                    }
                    (1, n) if n > 0 => {
                        let zone = &mut sampler.zones[dice.roll(n)];
                        zone.root = dice.roll(128) as u8;
                        zone.keys = [dice.roll(60) as u8, 60 + dice.roll(60) as u8];
                        zone.loop_end = Some(dice.beat()).filter(|e| *e > 0.0);
                    }
                    (2, _) => {
                        sampler.slices = !sampler.slices;
                        sampler.slicing.hand = (0..dice.roll(4)).map(|k| k as f64 + dice.beat() / 64.0).collect();
                    }
                    _ => {
                        sampler.add([crate::model::sampler::Zone::default()]);
                    }
                }
            }
            // Inputs from one another too, a loop between two people as much as the sends are.
            26 => {
                if let Some(source) = source(&p.input_sources(t), dice) {
                    let _ = p.set_input(t, crate::model::TrackInput::Source(source));
                }
            }
            _ => {
                p.sections.push(crate::model::Section { start: dice.beat() + 1.0, beats_per_bar: 3, swing: 0.0, swing_unit: crate::model::SWING_UNIT, scale: None });
                p.sections.sort_by(|a, b| a.start.total_cmp(&b.start));
                p.sections.dedup_by(|a, b| a.start == b.start);
            }
        }
        // As its mms does every frame.
        p.fit_routing();
    }

    #[test]
    fn what_differs_makes_the_one_of_the_other_and_takes_it_back() {
        let mut dice = Dice(7);
        let mut project = Project::demo();
        for step in 0..400 {
            let before = doc(&project);
            for _ in 0..=dice.roll(4) {
                edit(&mut project, &mut dice);
            }
            let after = doc(&project);
            let ops = diff(before.clone(), &after, nothing);
            let mut made = before.clone();
            assert_eq!(redo(&mut made, &ops), ops, "step {step}: each does what it says");
            assert!(same(&made, &after, nothing), "step {step}");
            assert_eq!(undo(&mut made, &ops), ops, "step {step}: and back");
            assert!(same(&made, &before, nothing), "step {step}");
            let saved: Vec<Op> = ops.iter().map(|op| Op::from_element(&Element::from_xml(&String::from_utf8(op.to_element().to_xml()).unwrap()).unwrap()).unwrap()).collect();
            assert_eq!(saved, ops, "step {step}: as a history keeps them");
        }
    }

    #[test]
    fn a_clip_taken_to_another_track_keeps_what_others_do_in_it() {
        let mut project = Project::demo();
        let start = doc(&project);
        let clip = project.tracks[1].clips.remove(0);
        let id = clip.id;
        project.tracks[2].clips.push(clip);
        let moved = diff(start.clone(), &doc(&project), nothing);
        assert!(matches!(&moved[..], [Op::Move { key, .. }] if *key == format!("clip#{}", id.0)), "{moved:?}");
        // Someone else adds a note in it and renames it, not knowing yet that it went.
        let mut theirs = Project::demo();
        let other = theirs.clip_mut(id).unwrap();
        other.name = "Theirs".into();
        let ClipContent::Midi(m) = &mut other.content else { panic!() };
        let note = m.add(Note::new(72, 1.0, 1.0, 0.8));
        let edits = diff(start.clone(), &doc(&theirs), nothing);
        let mut both = start.clone();
        apply(&mut both, &edits);
        apply(&mut both, &moved);
        let (merged, _) = read_document(&both).unwrap();
        let has_theirs = |p: &Project, track: usize| {
            let clip = p.tracks[track].clips.iter().find(|c| c.id == id).expect("the clip is on the track");
            let ClipContent::Midi(m) = &clip.content else { panic!() };
            clip.name == "Theirs" && m.notes.iter().any(|n| n.id == note)
        };
        assert!(has_theirs(&merged, 2));
        // Taking it back puts it where it was, with what they did still in it.
        assert_eq!(undo(&mut both, &moved).len(), 1);
        assert!(has_theirs(&read_document(&both).unwrap().0, 1));
    }

    #[test]
    fn taking_a_step_back_leaves_what_others_changed_since() {
        let mut project = Project::demo();
        let mut doc_now = doc(&project);
        let mut step = |project: &mut Project, edit: &dyn Fn(&mut Project)| {
            edit(project);
            let next = doc(project);
            let ops = diff(std::mem::replace(&mut doc_now, next.clone()), &next, nothing);
            (ops, next)
        };
        let (mine, _) = step(&mut project, &|p| {
            p.tempo = 90.0;
            p.tracks[0].name = "Mine".into();
        });
        let (_, mut now) = step(&mut project, &|p| p.tempo = 140.0);
        let undone = undo(&mut now, &mine);
        let (p, _) = read_document(&now).unwrap();
        assert_eq!((p.tempo, p.tracks[0].name.as_str()), (140.0, Project::demo().tracks[0].name.as_str()), "their tempo stays, my name goes");
        assert_eq!(undone.len(), 1, "only what was taken back can be made again");
        assert_eq!(redo(&mut now, &undone).len(), 1);
        let (p, _) = read_document(&now).unwrap();
        assert_eq!((p.tempo, p.tracks[0].name.as_str()), (140.0, "Mine"));
    }

    #[test]
    fn a_track_taken_back_stays_for_what_others_put_on_it() {
        let mut project = Project::demo();
        let before = doc(&project);
        let track = project.add_track("New");
        let mut now = doc(&project);
        let ops = diff(before, &now, nothing);
        let clip = project.new_clip(ClipKind::Midi, 0.0, 4.0);
        let theirs = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        let with = doc(&project);
        let edit = diff(now.clone(), &with, nothing);
        apply(&mut now, &edit);
        let undone = undo(&mut now, &ops);
        assert_eq!(undone.len(), 1);
        assert!(read_document(&now).unwrap().0.track(track).is_some_and(|t| t.clips.iter().any(|c| c.id == theirs)));
        // Their clip gone, it goes.
        undo(&mut now, &edit);
        assert_eq!(undo(&mut now, &ops).len(), ops.len());
        assert!(read_document(&now).unwrap().0.track(track).is_none());
    }

    #[test]
    fn two_lanes_for_one_parameter_become_one() {
        let start = doc(&Project::demo());
        let lane = |beats: [f64; 2]| {
            let mut p = Project::demo();
            let lane = p.tracks[3].ensure_lane(ParamTarget::Pan);
            p.tracks[3].automation[lane].points = beats.map(|b| AutomationPoint::new(b, 0.5)).to_vec();
            diff(start.clone(), &doc(&p), nothing)
        };
        let mut both = start.clone();
        apply(&mut both, &lane([0.0, 8.0]));
        apply(&mut both, &lane([4.0, 8.0]));
        let (p, _) = read_document(&both).unwrap();
        let lanes: Vec<_> = p.tracks[3].automation.iter().filter(|l| l.target == ParamTarget::Pan).collect();
        assert_eq!(lanes.len(), 1);
        assert_eq!(lanes[0].points.iter().map(|p| p.beat).collect::<Vec<_>>(), [0.0, 4.0, 8.0]);
    }

    /// Everyone's changes reach the others in one order; until then each sees their own on top.
    #[test]
    fn everyone_ends_up_with_the_same_whatever_they_do_at_once() {
        for seed in 1..40 {
            let mut dice = Dice(seed * 7919);
            let start = doc(&Project::demo());
            let mut shared = start.clone();
            let mut round: Vec<(u64, Vec<Op>)> = Vec::new();
            for seat in 0..3 {
                ids::take_seat(Some(seat));
                let mut mine = read_document(&start).unwrap().0;
                for _ in 0..12 {
                    let before = doc(&mine);
                    edit(&mut mine, &mut dice);
                    round.push((seat, diff(before, &doc(&mine), nothing)));
                }
            }
            ids::take_seat(None);
            // In any order that keeps each person's own.
            let mut queues: Vec<std::collections::VecDeque<Vec<Op>>> = (0..3).map(|s| round.iter().filter(|r| r.0 == s).map(|r| r.1.clone()).collect()).collect();
            let mut order = Vec::new();
            while queues.iter().any(|q| !q.is_empty()) {
                if let Some(ops) = queues[dice.roll(3)].pop_front() {
                    order.push(ops);
                }
            }
            let mut copies = vec![start.clone(); 2];
            for ops in &order {
                apply(&mut shared, ops);
                copies.iter_mut().for_each(|c| apply(c, ops));
            }
            assert!(copies.iter().all(|c| same(c, &shared, nothing)), "seed {seed}");
            let (project, _) = read_document(&shared).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            let mut seen = HashSet::new();
            let clips = project.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id).chain(t.devices.iter().map(|d| d.id)).chain([t.id]));
            assert!(clips.into_iter().all(|id: Uid| seen.insert(id)), "seed {seed}: every id once");
        }
    }

    #[test]
    fn what_two_people_did_at_once_holds_together() {
        let mut base = Project::demo();
        let (t, c) = base.tracks.iter().enumerate().find_map(|(t, track)| Some((t, track.clips.iter().position(|c| c.kind() == ClipKind::Midi)?))).unwrap();
        base.tracks[t].clips[c].content.slices_mut().begin((0.0, 4.0));
        let start = doc(&base);
        let by = |seat: u64, edit: &dyn Fn(&mut Project)| {
            ids::take_seat(Some(seat));
            let mut p = read_document(&start).unwrap().0;
            edit(&mut p);
            ids::take_seat(None);
            diff(start.clone(), &doc(&p), nothing)
        };
        let both = |one: Vec<Op>, other: Vec<Op>| {
            let read = |a: &[Op], b: &[Op]| {
                let mut both = start.clone();
                apply(&mut both, a);
                apply(&mut both, b);
                read_document(&both).unwrap().0
            };
            (read(&one, &other), read(&other, &one))
        };
        // Both cut the same slice: it has both cuts, whoever was first.
        let cut = |seat, beat| by(seat, &|p: &mut Project| {
            p.tracks[t].clips[c].content.slices_mut().cut(beat, (0.0, 4.0)).unwrap();
        });
        let (a, b) = both(cut(1, 1.0), cut(2, 2.0));
        for p in [a, b] {
            let slices: Vec<(f64, f64, f64)> = p.tracks[t].clips[c].content.slices().iter().map(|s| (s.start, s.length, s.source)).collect();
            assert_eq!(slices, [(0.0, 1.0, 0.0), (1.0, 1.0, 1.0), (2.0, 2.0, 2.0)]);
        }
        // Both change the pitch of the same sung note and one of another: one of both is heard of the
        // first, the same whoever was first, and the other's as well.
        let found = [(0.0, 60.2), (1.0, 64.1)].map(|(at, pitch)| crate::model::PitchNote::found(at, at + 0.8, pitch));
        let (at, k) = base.tracks.iter().enumerate().find_map(|(t, track)| Some((t, track.clips.iter().position(|c| c.kind() == ClipKind::Audio)?))).unwrap();
        let sing = |seat, notes: &'static [f64], by_much: f64| by(seat, &move |p: &mut Project| {
            let ClipContent::Audio(m) = &mut p.tracks[at].clips[k].content else { unreachable!() };
            m.pitch.change(&found, notes, |n| n.edit.shift = by_much);
        });
        let (a, b) = both(sing(1, &[0.1], 1.0), sing(2, &[0.1, 1.1], 2.0));
        let heard = |p: &Project| {
            let ClipContent::Audio(m) = &p.tracks[at].clips[k].content else { unreachable!() };
            m.pitch.iter().map(|n| (n.start, n.edit.shift)).collect::<Vec<_>>()
        };
        assert_eq!(heard(&a), heard(&b));
        assert!(heard(&a).len() == 2 && heard(&a)[1] == (1.0, 2.0), "{:?}", heard(&a));
        // One groups two tracks while the other deletes the group's neighbour and moves one of them.
        let ids: Vec<Uid> = base.tracks.iter().map(|t| t.id).collect();
        let group = by(1, &|p| {
            p.group_tracks(&[ids[0], ids[2]]).unwrap();
        });
        let moved = by(2, &|p| {
            p.move_tracks(&[ids[2]], None, None);
            p.remove_track(ids[1]);
        });
        let (a, b) = both(group, moved);
        for p in [a, b] {
            for (i, track) in p.tracks.iter().enumerate() {
                let Some(parent) = track.parent else { continue };
                let g = p.track_index(parent).expect("its group is there");
                assert!(g < i && i < p.block_end(g), "{} is in its group's block", track.name);
            }
            assert!(p.track(ids[1]).is_none() && ids[2..].iter().all(|id| p.track(*id).is_some()));
        }
        // One takes a drum machine away while the other puts an effect on one of its outputs.
        let track = base.add_track("Kit");
        let machine = base.new_id();
        base.track_mut(track).unwrap().insert_device(Device::create("Drum Machine", machine).unwrap());
        let start = doc(&base);
        let change = |edit: &dyn Fn(&mut Project)| {
            let mut p = read_document(&start).unwrap().0;
            edit(&mut p);
            diff(start.clone(), &doc(&p), nothing)
        };
        let gone = change(&|p| p.track_mut(track).unwrap().remove_device(machine));
        let added = change(&|p| {
            let echo = Device::create("Delay", p.new_id()).unwrap();
            p.track_mut(track).unwrap().insert_in_chain(echo, Some(crate::model::Branch { source: machine, output: 1 }), 0);
        });
        let mut both = start.clone();
        apply(&mut both, &gone);
        apply(&mut both, &added);
        assert!(read_document(&both).unwrap().0.track(track).unwrap().devices.is_empty(), "no effect is left on an output that is gone");
    }

    #[test]
    fn runs_of_changes_are_quick() {
        let mut project = Project::empty();
        let track = project.add_track("Notes");
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 4000.0);
        if let ClipContent::Midi(m) = &mut clip.content {
            m.notes = (0..12000).map(|i| Note { id: i + 1, ..Note::new(60, i as f64 / 4.0, 0.25, 0.7) }).collect();
        }
        let id = clip.id;
        project.track_mut(track).unwrap().clips.push(clip);
        let before = doc(&project);
        if let ClipContent::Midi(m) = &mut project.clip_mut(id).unwrap().content {
            m.notes.retain(|n| n.id % 3 != 0);
            m.notes.iter_mut().for_each(|n| n.pitch += 1);
            let last = m.notes.len();
            m.notes.extend((0..3000).map(|i| Note { id: 20000 + i, ..Note::new(50, i as f64, 0.5, 0.5) }));
            m.notes[last].pitch = 51;
        }
        let after = doc(&project);
        let started = std::time::Instant::now();
        let ops = diff(before, &after, nothing);
        let mut back = after.clone();
        undo(&mut back, &ops);
        assert_eq!(ops.len(), 4000 + 8000 + 3000);
        assert!(started.elapsed() < std::time::Duration::from_secs(4), "{:?}", started.elapsed());
    }
}
