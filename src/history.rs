use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::changes::{self, Op, diff};
use crate::file::xml::Element;
use crate::file::{document, read_document};
use crate::model::{Project, Uid};
use crate::session::Selection;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub label: String,
    pub time: u64,
    pub ops: Vec<Op>,
    /// What it did to plugins that `ops` don't tell.
    pub states: Vec<StateChange>,
    pub parent: usize,
}

/// A plugin put into another state, by a preset: what its parameters don't tell of it, which the
/// project's XML hasn't.
#[derive(Clone, Debug, PartialEq)]
pub struct StateChange {
    pub device: Uid,
    pub before: Arc<[u8]>,
    pub after: Arc<[u8]>,
}

/// A step someone else took in a project shared with them: shown in its place among one's own, but
/// not one's own to take back or go to.
#[derive(Clone, Debug, PartialEq)]
pub struct Theirs {
    /// Their seat in the session, which gives their colour, and their name.
    pub seat: u8,
    pub by: String,
    pub label: String,
    pub time: u64,
    pub ops: Vec<Op>,
    /// How many of one's own entries there were when it came.
    pub after: usize,
}

/// A row of the history as it tells what was done, in the order it was: one's own entry at a
/// position (0 for where it starts), or someone else's step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Mine(usize),
    Theirs(usize),
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// A project as its steps tell it: everything in it but the next id, which never goes back, so
/// what is made after a step was taken back isn't taken for what was there before.
fn written(project: &Project, selection: &Selection) -> Element {
    let mut doc = document(project, selection, false);
    for el in doc.children.iter_mut().filter(|el| el.name == "project") {
        el.attrs.retain(|(k, _)| k != "nextId");
    }
    doc
}

/// A step leaves nothing out.
fn nothing(_: &str, _: Option<&str>) -> bool {
    false
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { one.to_string() } else { format!("{n} {many}") }
}

fn titled(name: &str) -> String {
    let mut c = name.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// Says what `ops` did, which made `after`.
pub fn describe(ops: &[Op], after: &Element) -> String {
    let content: Vec<&Op> = ops.iter().filter(|op| op.path().first().is_none_or(|key| key != "selection")).collect();
    // What the clip bank takes in goes with the step that made it, which says what was done.
    let banked = |op: &&Op| op.path().get(1).is_some_and(|key| key == "bank");
    let content: Vec<&Op> = match content.iter().all(banked) {
        true if !content.is_empty() => return if content.iter().all(|op| matches!(op, Op::Remove { .. })) { "Remove from Clip Bank".into() } else { "Edit Clip Bank".into() },
        _ => content.into_iter().filter(|op| !banked(op)).collect(),
    };
    // What was sent to a return goes with it, and comes back with it.
    let sent = |op: &&Op| op.path().iter().any(|key| key == "sends");
    if !content.is_empty() && content.iter().all(sent) {
        let pre = content.iter().any(|op| matches!(op, Op::Set { key, .. } if key == "pre"));
        return if pre { "Send Before or After Fader" } else { "Send" }.into();
    }
    let content: Vec<&Op> = content.into_iter().filter(|op| !sent(op)).collect();
    // The first that is one of these, and how many of its kind there are with it.
    let first = |wanted: fn(&Op) -> bool| {
        let found = content.iter().copied().find(|op| wanted(op))?;
        Some((found, content.iter().filter(|op| wanted(op) && op.kind() == found.kind()).count()))
    };
    let (added, removed) = (first(|op| matches!(op, Op::Insert { .. })), first(|op| matches!(op, Op::Remove { .. })));
    if let Some((op @ (Op::Insert { element, .. } | Op::Remove { element, .. }), n)) = added.or(removed) {
        let moved = added.is_some() && removed.is_some_and(|(r, _)| r.kind() == op.kind()) && element.get("id").is_none();
        let verb = if moved { "Edit" } else if added.is_some() { "Add" } else { "Delete" };
        return match element.name.as_str() {
            "point" if moved => "Edit Automation".into(),
            "device" => format!("{verb} {}", element.get("type").unwrap_or("Device")),
            "note" => format!("{verb} {}", plural(n, "Note", "Notes")),
            "clip" => format!("{verb} {}", plural(n, "Clip", "Clips")),
            "track" if element.get("return").is_some() => format!("{verb} Return"),
            "track" => format!("{verb} {}", plural(n, "Track", "Tracks")),
            "point" => format!("{verb} Automation {}", plural(n, "Point", "Points")),
            "lane" => format!("{verb} Automation Lane"),
            // What it was set to follow comes with a modulator's source being a sound, and goes.
            "follow" => "Modulator Source".into(),
            "pitch" => if added.is_some() { "Edit Pitch" } else { "Reset Pitch" }.into(),
            "warp" => format!("{verb} {}", plural(n, "Stretch Marker", "Stretch Markers")),
            "zone" => format!("{verb} {}", plural(n, "Zone", "Zones")),
            // A Sampler's loop is there from when something is set of how it is sliced.
            "loop" => "Edit Slices".into(),
            other => format!("{verb} {}", titled(other)),
        };
    }
    if let Some((op @ Op::Move { path, to, .. }, n)) = first(|op| matches!(op, Op::Move { .. })) {
        let name = titled(op.kind());
        return if path == to { format!("Reorder {name}") } else { format!("Move {}", plural(n, &name, &format!("{name}s"))) };
    }
    let Some(Op::Set { path, key, new, .. }) = content.first().copied() else { return "Select".into() };
    let el = changes::find(after, path);
    let name = el.map_or("", |e| e.name.as_str());
    let n = content.iter().filter(|op| matches!(op, Op::Set { key: k, .. } if k == key)).count();
    match (name, key.as_str()) {
        ("clip", "start") => format!("Move {}", plural(n, "Clip", "Clips")),
        ("clip", "length") | ("clip", "offset") => format!("Resize {}", plural(n, "Clip", "Clips")),
        ("clip", "muted") => "Mute Clip".into(),
        ("clip", "name") => "Rename Clip".into(),
        ("clip", "media") => "Set Media".into(),
        ("clip", "stretch") => "Stretch Mode".into(),
        ("clip", "picture") => "Picture Mode".into(),
        ("pitch", _) => "Edit Pitch".into(),
        ("warp", _) => "Move Stretch Marker".into(),
        ("zone", "keys" | "velocities" | "root") => format!("Move {}", plural(n, "Zone", "Zones")),
        ("zone", "media") | ("loop", "media") => "Set Sample".into(),
        ("sampler", "plays") => if new.is_some() { "Play Slices" } else { "Play Zones" }.into(),
        ("loop", _) => "Edit Slices".into(),
        ("note", "start") | ("note", "pitch") => format!("Move {}", plural(n, "Note", "Notes")),
        ("note", "length") => format!("Resize {}", plural(n, "Note", "Notes")),
        ("note", "velocity") => "Change Velocity".into(),
        ("note", "slide") => "Slide Note".into(),
        ("note", "pressure") => "Edit Pressure".into(),
        ("note", "timbre") => "Edit Timbre".into(),
        ("param", "value") => format!("Set {}", el.and_then(|e| e.get("name")).unwrap_or("Parameter")),
        ("volume", _) => "Volume".into(),
        ("pan", _) => "Pan".into(),
        ("track", "name") => "Rename Track".into(),
        ("track", "mute") => if new.as_deref() == Some("true") { "Mute" } else { "Unmute" }.into(),
        ("track", "solo") => if new.as_deref() == Some("true") { "Solo" } else { "Unsolo" }.into(),
        ("track", "arm") => if new.as_deref() == Some("true") { "Arm" } else { "Disarm" }.into(),
        ("track", "input") => "Track Input".into(),
        ("track", "monitor") => "Monitoring".into(),
        ("track", "color") | ("clip", "color") => "Change Color".into(),
        ("track", "height") => "Track Height".into(),
        ("track", "automationOpen") => "Toggle Automation".into(),
        ("track", "ownProcess") => "Plugin Process".into(),
        ("device", "enabled") => "Toggle Device".into(),
        ("device", "sidechain") => "Sidechain".into(),
        ("device", "folded") => format!("{} {}", if new.as_deref() == Some("true") { "Fold" } else { "Unfold" }, el.and_then(|e| e.get("type")).unwrap_or("Device")),
        ("device", "modulatorsFolded") => if new.as_deref() == Some("true") { "Fold Modulators" } else { "Unfold Modulators" }.into(),
        ("follow", "from") => "Followed Sound".into(),
        ("point", _) => "Edit Automation".into(),
        ("project", "tempo") => "Tempo".into(),
        ("project", "beatsPerBar") => "Time Signature".into(),
        ("project", "loopStart") | ("project", "loopEnd") => "Set Loop".into(),
        ("launcher", "rows") => "Clip Launcher Rows".into(),
        ("settings", _) => "Change Settings".into(),
        _ => format!("Edit {}", titled(name)),
    }
}

/// Whether `op` changes the project, not only what is selected.
fn in_project(op: &Op) -> bool {
    op.path().first().is_none_or(|key| key != "selection")
}

/// What a step that only set attributes set.
fn set(ops: &[Op]) -> Option<Vec<(&[String], &str)>> {
    let mut out = ops.iter().map(|op| if let Op::Set { path, key, .. } = op { Some((path.as_slice(), key.as_str())) } else { None }).collect::<Option<Vec<_>>>()?;
    out.sort();
    Some(out)
}

pub fn mergeable(a: &[Op], b: &[Op]) -> bool {
    set(a).is_some_and(|x| set(b).is_some_and(|y| x == y))
}

/// Puts `next`, which set the same as `ops` did, into them.
pub fn merge(ops: &mut Vec<Op>, next: Vec<Op>) {
    for op in next {
        let Op::Set { path, key, new, .. } = op else { continue };
        if let Some(Op::Set { new: target, .. }) = ops.iter_mut().find(|o| matches!(o, Op::Set { path: p, key: k, .. } if *p == path && *k == key)) {
            *target = new;
        }
    }
    ops.retain(|op| !matches!(op, Op::Set { old, new, .. } if old == new));
}

/// How soon after a step one that sets the same again goes into it, in milliseconds.
pub const MERGE_WINDOW: u64 = 1500;

pub struct History {
    entries: Vec<Entry>,
    cursor: usize,
    active: HashMap<usize, usize>,
    doc: Element,
    stable: (Project, Selection),
    jumps: u64,
    revision: u64,
    /// Once others have changed the project too: its entries tell only what was done here, and it
    /// doesn't go back before this one, which made the project they share.
    shared: Option<usize>,
    /// What others did meanwhile, in the order it came.
    theirs: Vec<Theirs>,
    /// What the steps taken here since others were last told are called.
    told: Vec<String>,
    /// What the next step does to plugins' states.
    changed: Vec<StateChange>,
    /// The states plugins are to be put into since the last jumps.
    due: HashMap<Uid, Arc<[u8]>>,
}

pub fn base() -> Element {
    written(&Project::empty(), &Selection::default())
}

fn carry_states(target: &mut Project, from: &Project) {
    let states: HashMap<Uid, Arc<[u8]>> = from
        .tracks
        .iter()
        .chain(std::iter::once(&from.master))
        .flat_map(|t| &t.devices)
        .filter_map(|d| Some((d.id, d.plugin.as_ref()?.state.clone()?)))
        .collect();
    for device in target.tracks.iter_mut().chain(std::iter::once(&mut target.master)).flat_map(|t| &mut t.devices) {
        if let Some(plugin) = &mut device.plugin {
            plugin.state = states.get(&device.id).cloned();
        }
    }
}

/// The project `doc` tells, with what it doesn't tell from the one there was.
fn read(doc: &Element, from: &Project) -> Result<(Project, Selection), String> {
    let (mut project, selection) = read_document(doc)?;
    carry_states(&mut project, from);
    project.reserve_ids(from.next_id());
    Ok((project, selection))
}

impl History {
    fn of(entries: Vec<Entry>, cursor: usize, project: &Project, selection: &Selection) -> Self {
        Self {
            cursor,
            active: HashMap::new(),
            entries,
            doc: written(project, selection),
            stable: (project.clone(), selection.clone()),
            jumps: 0,
            revision: 0,
            shared: None,
            theirs: Vec::new(),
            told: Vec::new(),
            changed: Vec::new(),
            due: HashMap::new(),
        }
    }

    pub fn start(project: &Project, selection: &Selection, label: &str) -> Self {
        let ops = diff(base(), &written(project, selection), nothing);
        if ops.is_empty() {
            return Self::of(Vec::new(), 0, project, selection);
        }
        let mut history = Self::of(vec![Entry { label: label.into(), time: now_ms(), ops, states: Vec::new(), parent: 0 }], 1, project, selection);
        history.active.insert(0, 1);
        history
    }

    pub fn restore(saved: Saved, project: &Project, selection: &Selection) -> Self {
        let cursor = saved.cursor.min(saved.entries.len());
        let mut history = Self::of(saved.entries, cursor, project, selection);
        history.shared = saved.shared;
        history.theirs = saved.theirs;
        for (i, e) in history.entries.iter().enumerate() {
            history.active.insert(e.parent, i + 1);
        }
        let path = history.ancestry(cursor);
        for pair in path.windows(2) {
            history.active.insert(pair[1], pair[0]);
        }
        history
    }

    pub fn parent_of(&self, position: usize) -> Option<usize> {
        (position > 0).then(|| self.entries.get(position - 1).map_or(0, |e| e.parent))
    }

    fn ancestry(&self, position: usize) -> Vec<usize> {
        let mut out = vec![position];
        let mut at = position;
        while let Some(parent) = self.parent_of(at) {
            if out.len() > self.entries.len() + 1 {
                break;
            }
            out.push(parent);
            at = parent;
        }
        out
    }

    pub fn redo_target(&self) -> Option<usize> {
        self.active
            .get(&self.cursor)
            .copied()
            .filter(|c| self.parent_of(*c) == Some(self.cursor))
            .or_else(|| (1..=self.entries.len()).rev().find(|p| self.parent_of(*p) == Some(self.cursor)))
    }

    /// Where Undo goes.
    pub fn undo_target(&self) -> Option<usize> {
        self.parent_of(self.cursor).filter(|p| self.shared.is_none_or(|first| *p >= first))
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The steps others took in the project, in the order they came.
    pub fn theirs(&self) -> &[Theirs] {
        &self.theirs
    }

    /// Everything that was done, one's own and others', in the order it was.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::with_capacity(self.entries.len() + self.theirs.len() + 1);
        let mut theirs = self.theirs.iter().enumerate().peekable();
        for position in 0..=self.entries.len() {
            rows.push(Row::Mine(position));
            while let Some((i, _)) = theirs.next_if(|(_, t)| t.after <= position || position == self.entries.len()) {
                rows.push(Row::Theirs(i));
            }
        }
        rows
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Goes up whenever the project as of its last step changes.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The project as of its last step, as XML.
    pub fn doc(&self) -> &Element {
        &self.doc
    }

    /// Has the next step change a plugin's state too.
    pub fn note_state(&mut self, change: StateChange) {
        self.changed.push(change);
    }

    /// The states plugins are to be put into, after `jump`.
    pub fn take_due(&mut self) -> HashMap<Uid, Arc<[u8]>> {
        std::mem::take(&mut self.due)
    }

    /// Makes what changed since the last step a step, called `label` or by what it did. The clip
    /// bank takes in the clips it made or changed as part of it, so taking it back takes that back
    /// too.
    pub fn commit(&mut self, project: &mut Project, selection: &Selection, interacting: bool, label: Option<String>) {
        if interacting || (self.changed.is_empty() && self.stable.0 == *project && self.stable.1 == *selection) {
            return;
        }
        project.update_bank(&self.stable.0);
        self.stable = (project.clone(), selection.clone());
        let next = written(project, selection);
        let ops = diff(std::mem::replace(&mut self.doc, Element::new("")), &next, nothing);
        self.doc = next;
        let states = std::mem::take(&mut self.changed);
        if ops.is_empty() && states.is_empty() {
            return;
        }
        self.revision += 1;
        let label = label.unwrap_or_else(|| describe(&ops, &self.doc));
        if !states.is_empty() || ops.iter().any(in_project) {
            self.tell(label.clone());
        }
        let time = now_ms();
        let merged = self.cursor > 0
            && self.cursor == self.entries.len()
            && self.entries.last().is_some_and(|last| {
                states.is_empty() && last.states.is_empty() && last.label == label && time.saturating_sub(last.time) < MERGE_WINDOW && mergeable(&last.ops, &ops)
            });
        if merged {
            let last = self.entries.last_mut().unwrap();
            merge(&mut last.ops, ops);
            last.time = time;
            if last.ops.is_empty() {
                let parent = last.parent;
                self.entries.pop();
                self.active.retain(|_, c| *c <= self.entries.len());
                let len = self.entries.len();
                self.theirs.iter_mut().rev().take_while(|t| t.after > len).for_each(|t| t.after = len);
                self.cursor = parent;
                return;
            }
        } else {
            self.entries.push(Entry { label, time, ops, states, parent: self.cursor });
            self.active.insert(self.cursor, self.entries.len());
        }
        self.cursor = self.entries.len();
    }

    /// Goes to entry `target`, taking back or making again the steps on the way. Says whether that
    /// changed anything: others may have changed since all that they did.
    pub fn jump(&mut self, target: usize, project: &mut Project, selection: &mut Selection) -> Result<bool, String> {
        let target = target.min(self.entries.len());
        if target == self.cursor || self.shared.is_some_and(|first| target < first) {
            return Ok(false);
        }
        let up = self.ancestry(self.cursor);
        let down = self.ancestry(target);
        let common = *up.iter().find(|p| down.contains(p)).unwrap_or(&0);
        let mut doc = self.doc.clone();
        let mut made: Vec<(usize, Vec<Op>)> = Vec::new();
        for &position in up.iter().take_while(|p| **p != common) {
            made.push((position, changes::undo(&mut doc, &self.entries[position - 1].ops)));
        }
        let descent: Vec<usize> = down.iter().take_while(|p| **p != common).copied().collect();
        for &position in descent.iter().rev() {
            made.push((position, changes::redo(&mut doc, &self.entries[position - 1].ops)));
        }
        let (back, forth) = (made.len() - descent.len(), descent.len());
        let mut due = HashMap::new();
        for (i, (position, _)) in made.iter().enumerate() {
            due.extend(self.entries[position - 1].states.iter().map(|s| (s.device, if i < back { &s.before } else { &s.after }.clone())));
        }
        let changed = !due.is_empty() || made.iter().any(|(_, ops)| !ops.is_empty());
        let label = |position: usize| &self.entries[position - 1].label;
        let said = match (back, forth) {
            (1, 0) => format!("Undo {}", label(self.cursor)),
            (n, 0) => format!("Undo {n} Steps"),
            (0, 1) => format!("Redo {}", label(target)),
            (0, n) => format!("Redo {n} Steps"),
            _ => format!("Go to {}", label(target)),
        };
        (*project, *selection) = read(&doc, project)?;
        self.stable = (project.clone(), selection.clone());
        self.doc = doc;
        self.cursor = target;
        self.jumps += 1;
        self.revision += 1;
        if !due.is_empty() || made.iter().any(|(_, ops)| ops.iter().any(in_project)) {
            self.tell(said);
        }
        self.due.extend(due);
        for (position, ops) in made {
            self.entries[position - 1].ops = ops;
        }
        for position in descent {
            self.active.insert(self.entries[position - 1].parent, position);
        }
        Ok(changed)
    }

    /// Goes up when it undoes or redoes, or takes in what others changed: whenever the project is
    /// another than the panels left it.
    pub fn jumps(&self) -> u64 {
        self.jumps
    }

    pub fn undo(&mut self, project: &mut Project, selection: &mut Selection) {
        while let Some(parent) = self.undo_target() {
            if self.jump(parent, project, selection) != Ok(false) {
                break;
            }
        }
    }

    pub fn redo(&mut self, project: &mut Project, selection: &mut Selection) {
        while let Some(child) = self.redo_target() {
            if self.jump(child, project, selection) != Ok(false) {
                break;
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        self.undo_target().is_some()
    }

    pub fn can_redo(&self) -> bool {
        self.redo_target().is_some()
    }

    /// Notes that a step called `label` was taken here, for the others.
    fn tell(&mut self, label: String) {
        if self.shared.is_some() && !self.told.contains(&label) {
            self.told.push(label);
        }
    }

    /// What the steps taken here since the last time are called, for others: their changes go to
    /// them together.
    pub fn told(&mut self) -> String {
        let told = self.told.join(", ");
        self.told.clear();
        told
    }

    /// Notes the step called `label` that the person in `seat`, `by`, took at `time`, which made
    /// `ops`. One that sets again what their last did, quickly after it, goes into that.
    pub fn hear(&mut self, seat: u8, by: String, label: String, ops: Vec<Op>, time: u64) {
        // Theirs is among the last few if it is quick enough to go into: others take only so many
        // steps meanwhile.
        let start = self.theirs.len().saturating_sub(64);
        let last = self.theirs[start..].iter().rposition(|t| t.seat == seat).map(|i| start + i).filter(|i| {
            let t = &self.theirs[*i];
            t.label == label && time.saturating_sub(t.time) < MERGE_WINDOW && mergeable(&t.ops, &ops)
        });
        if let Some(i) = last {
            let t = &mut self.theirs[i];
            merge(&mut t.ops, ops);
            t.time = time;
            if t.ops.is_empty() {
                self.theirs.remove(i);
            }
            return;
        }
        self.theirs.push(Theirs { seat, by, label, time, ops, after: self.entries.len() });
    }

    /// From here on others change the project too.
    pub fn share(&mut self) {
        self.shared.get_or_insert(self.cursor.min(1));
    }

    /// Takes in what others changed, which `change` makes in the project's XML. No step tells it;
    /// what is being edited here and isn't a step yet goes on over it.
    pub fn take_in(&mut self, project: &mut Project, selection: &mut Selection, change: impl FnOnce(&mut Element)) -> Result<(), String> {
        let editing = match self.stable.0 == *project && self.stable.1 == *selection {
            true => Vec::new(),
            false => diff(self.doc.clone(), &written(project, selection), nothing),
        };
        let mut doc = self.doc.clone();
        change(&mut doc);
        let (p, mut s) = read(&doc, project)?;
        s.prune(&p);
        self.doc = written(&p, &s);
        self.stable = (p, s);
        self.jumps += 1;
        self.revision += 1;
        (*project, *selection) = self.stable.clone();
        if !editing.is_empty() {
            let mut doc = self.doc.clone();
            changes::apply(&mut doc, &editing);
            (*project, *selection) = read(&doc, project)?;
        }
        Ok(())
    }

    /// The project as its entries up to `upto` make it from nothing.
    pub fn replay(&self, upto: usize) -> Result<(Project, Selection), String> {
        if self.shared.is_some() {
            return Err("others changed this project too, which its history doesn't tell".into());
        }
        let mut doc = base();
        for &position in self.ancestry(upto.min(self.entries.len())).iter().rev().skip(1) {
            let ops = &self.entries[position - 1].ops;
            if changes::redo(&mut doc, ops).len() != ops.len() {
                return Err(format!("entry {position} doesn't follow from those before it"));
            }
        }
        read_document(&doc)
    }
}

/// The version of what a history is saved as. One saved as another isn't read: the project opens
/// with a new one.
const VERSION: u32 = 2;

/// A history as a project file keeps it.
pub struct Saved {
    pub entries: Vec<Entry>,
    pub cursor: usize,
    shared: Option<usize>,
    pub theirs: Vec<Theirs>,
}

/// Where in the project file a state of a step is, called after what is in it: one step's before is
/// often another's after.
fn state_entry(state: &[u8]) -> String {
    use sha2::Digest;
    let hash = sha2::Sha256::digest(state);
    format!("history/{}.state", hash.iter().take(16).map(|b| format!("{b:02x}")).collect::<String>())
}

/// The states the steps of `history` have, each once, by where they are in the project file.
pub fn states(history: &History) -> std::collections::BTreeMap<String, &Arc<[u8]>> {
    history.entries.iter().flat_map(|e| &e.states).flat_map(|s| [&s.before, &s.after]).map(|state| (state_entry(state), state)).collect()
}

pub fn to_element(history: &History) -> Element {
    Element::new("history")
        .attr("version", VERSION)
        .attr("cursor", history.cursor)
        .attr_opt("shared", history.shared)
        .children(history.entries.iter().map(|e| {
            Element::new("entry").attr("label", &e.label).attr("parent", e.parent).attr("time", e.time).children(e.ops.iter().map(Op::to_element)).children(e.states.iter().map(|s| {
                Element::new("state").attr("device", s.device.0).attr("before", state_entry(&s.before)).attr("after", state_entry(&s.after))
            }))
        }))
        .children(history.theirs.iter().map(|t| {
            Element::new("theirs")
                .attr("seat", t.seat)
                .attr("by", &t.by)
                .attr("label", &t.label)
                .attr("after", t.after)
                .attr("time", t.time)
                .children(t.ops.iter().map(Op::to_element))
        }))
}

/// Reads a history, `blobs` giving what is in the project file by name.
pub fn from_element(el: &Element, blobs: &mut dyn FnMut(&str) -> Option<Vec<u8>>) -> Result<Option<Saved>, String> {
    if el.parse_or("version", 0)? != VERSION {
        return Ok(None);
    }
    let mut entries = Vec::new();
    let mut read: HashMap<String, Arc<[u8]>> = HashMap::new();
    let mut state = |el: &Element, key: &str| {
        let name = el.get(key)?;
        if !read.contains_key(name) {
            read.insert(name.to_string(), blobs(name)?.into());
        }
        read.get(name).cloned()
    };
    for (i, e) in el.all("entry").enumerate() {
        entries.push(Entry {
            label: e.get("label").unwrap_or("Edit").to_string(),
            time: e.parse_or("time", 0)?,
            ops: e.children.iter().filter(|c| c.name != "state").map(Op::from_element).collect::<Result<_, _>>()?,
            states: e.all("state").filter_map(|s| Some(StateChange { device: Uid(s.get("device")?.parse().ok()?), before: state(s, "before")?, after: state(s, "after")? })).collect(),
            parent: e.parse_or("parent", i)?.min(i),
        });
    }
    let mut theirs = Vec::new();
    for t in el.all("theirs") {
        theirs.push(Theirs {
            seat: t.parse_or("seat", 0)?,
            by: t.get("by").unwrap_or("Someone").to_string(),
            label: t.get("label").unwrap_or("Edit").to_string(),
            time: t.parse_or("time", 0)?,
            ops: t.children.iter().map(Op::from_element).collect::<Result<_, _>>()?,
            after: t.parse_or("after", entries.len())?.min(entries.len()),
        });
    }
    Ok(Some(Saved { cursor: el.parse_or("cursor", entries.len())?, shared: el.get("shared").map(|_| el.parse("shared")).transpose()?, entries, theirs }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ClipKind, Device, Note};

    type Edit = Box<dyn Fn(&mut Project, &mut Selection)>;

    fn edits() -> Vec<(&'static str, Edit)> {
        vec![
            ("write a script", Box::new(|p, _| {
                let device = crate::model::Device::create("Script", p.new_id()).unwrap();
                let id = device.id;
                p.tracks[0].devices.push(device);
                p.tracks[0].write_script(id, "local a = knob('A', { default = 0.5 })\n\treturn input:velocity(a)").unwrap();
                p.tracks[0].write_script(id, "return \"<&").unwrap();
            })),
            ("select", Box::new(|p, s| s.clips = [p.tracks[1].clips[0].id].into())),
            ("move", Box::new(|p, _| p.tracks[1].clips[0].start += 4.0)),
            ("resize", Box::new(|p, _| p.tracks[7].clips[0].length = 3.0)),
            ("add track", Box::new(|p, _| {
                p.add_track("Extra");
            })),
            ("reorder", Box::new(|p, _| {
                // The one added stays the last.
                let id = p.tracks[p.tracks.len() - 2].id;
                assert!(p.shift_track(id, true));
            })),
            ("new clip", Box::new(|p, s| {
                let clip = p.new_clip(ClipKind::Midi, 2.0, 4.0);
                s.clips = [clip.id].into();
                let last = p.tracks.len() - 1;
                p.tracks[last].clips.push(clip);
            })),
            ("add note", Box::new(|p, _| {
                let last = p.tracks.len() - 1;
                if let crate::model::ClipContent::Midi(m) = &mut p.tracks[last].clips[0].content {
                    m.add(Note::new(64, 0.5, 1.0, 0.7));
                    m.add(Note::new(67, 1.5, 1.0, 0.7));
                    m.add(Note::new(71, 2.5, 1.0, 0.7));
                }
            })),
            ("delete middle note", Box::new(|p, s| {
                let last = p.tracks.len() - 1;
                if let crate::model::ClipContent::Midi(m) = &mut p.tracks[last].clips[0].content {
                    m.notes.remove(1);
                }
                s.notes.clear();
            })),
            ("param", Box::new(|p, _| p.tracks[7].devices[0].params[1].value = 0.123)),
            ("volume", Box::new(|p, _| p.tracks[8].volume.value = 0.5)),
            ("rename", Box::new(|p, _| p.tracks[10].name = "Lead \"Vox\" & <more>".into())),
            ("add device", Box::new(|p, _| {
                let id = p.new_id();
                p.tracks[10].insert_device(Device::create("Delay", id).unwrap());
            })),
            ("remove clip", Box::new(|p, s| {
                p.tracks[12].clips.remove(0);
                s.prune(p);
            })),
            ("delete track", Box::new(|p, s| {
                p.tracks.remove(1);
                // As the app does every frame: it keyed another's Ducker.
                p.fit_routing();
                s.prune(p);
            })),
            ("tempo", Box::new(|p, _| p.tempo = 97.5)),
            ("settings", Box::new(|p, _| {
                p.settings.render_format = "mp3".into();
                p.settings.render_height = 720;
                p.settings.metronome = true;
            })),
            ("count in", Box::new(|p, _| {
                p.settings.count_in = 2;
            })),
            ("input", Box::new(|p, _| {
                p.tracks[8].input = crate::model::TrackInput::Stereo(2);
                p.tracks[8].monitor = crate::model::Monitor::In;
                p.tracks[8].arm = true;
            })),
            ("record audio", Box::new(|p, _| {
                // A recording over an audio clip: a take of it, which the comp picks.
                let clip = p.tracks.iter_mut().flat_map(|t| t.clips.iter_mut()).find(|c| c.kind() == ClipKind::Audio).unwrap();
                let crate::model::ClipContent::Audio(m) = &mut clip.content else { unreachable!() };
                let path = std::path::PathBuf::from("/recordings/Voice 1.wav");
                m.takes.push(crate::model::AudioTake { id: 1, media: Some(crate::media_store::id_for(&path)), path: Some(path), shift: 2.5, pitch: Default::default() });
                m.comp_range(1, 1.0, 3.0);
            })),
        ]
    }

    #[test]
    fn replay_and_undo_reproduce_every_state() {
        let mut project = Project::demo();
        let mut selection = Selection::default();
        let mut history = History::start(&project, &selection, "Demo");
        let mut states = vec![(project.clone(), selection.clone())];
        for (name, edit) in edits() {
            edit(&mut project, &mut selection);
            history.commit(&mut project, &selection, false, Some(name.to_string()));
            states.push((project.clone(), selection.clone()));
        }
        assert_eq!(history.entries().len(), states.len());
        for (i, (p, s)) in states.iter().enumerate() {
            let (rp, rs) = history.replay(i + 1).unwrap();
            assert_eq!(&rp, p, "replay {i}");
            assert_eq!(&rs, s, "replay selection {i}");
        }
        for (p, s) in states.iter().rev().skip(1) {
            history.undo(&mut project, &mut selection);
            assert_eq!(&project, p);
            assert_eq!(&selection, s);
        }
        history.undo(&mut project, &mut selection);
        assert_eq!(project, Project::empty());
        for (p, _) in &states {
            history.redo(&mut project, &mut selection);
            assert_eq!(&project, p);
        }
    }

    #[test]
    fn new_action_after_undo_starts_a_branch() {
        let mut project = Project::demo();
        let mut selection = Selection::default();
        let mut history = History::start(&project, &selection, "Demo");
        project.tempo = 100.0;
        history.commit(&mut project, &selection, false, None);
        history.undo(&mut project, &mut selection);
        project.tempo = 90.0;
        history.commit(&mut project, &selection, false, None);
        assert_eq!(history.entries().len(), 3);
        assert_eq!(history.entries()[2].parent, 1);
        assert!(!history.can_redo());
        history.jump(2, &mut project, &mut selection).unwrap();
        assert_eq!(project.tempo, 100.0);
        history.jump(3, &mut project, &mut selection).unwrap();
        assert_eq!(project.tempo, 90.0);
        history.undo(&mut project, &mut selection);
        assert_eq!(history.cursor(), 1);
        history.redo(&mut project, &mut selection);
        assert_eq!((history.cursor(), project.tempo), (3, 90.0));
        assert_eq!(history.replay(2).unwrap().0.tempo, 100.0);
        let restored = History::restore(from_element(&to_element(&history), &mut |_| None).unwrap().unwrap(), &project, &selection);
        assert_eq!(restored.redo_target(), None);
        assert_eq!(restored.parent_of(3), Some(1));
    }

    #[test]
    fn continuous_changes_merge_into_one_step() {
        let mut project = Project::demo();
        let selection = Selection::default();
        let mut history = History::start(&project, &selection, "Demo");
        for i in 0..20 {
            project.tracks[0].volume.value = i as f32 / 20.0;
            history.commit(&mut project, &selection, false, None);
        }
        assert_eq!(history.entries().len(), 2);
        assert_eq!(history.entries()[1].label, "Volume");
        let (replayed, _) = history.replay(2).unwrap();
        assert_eq!(replayed, project);
    }

    #[test]
    fn folding_a_device_and_its_modulators_are_steps_to_undo() {
        let mut project = Project::demo();
        let mut selection = Selection::default();
        let mut history = History::start(&project, &selection, "Demo");
        let name = project.tracks[7].devices[0].name.clone();
        let steps: [(fn(&mut Device), String); 3] = [
            (|d| d.folded = true, format!("Fold {name}")),
            (|d| d.folded = false, format!("Unfold {name}")),
            (|d| d.modulators_folded = true, "Fold Modulators".into()),
        ];
        for (edit, label) in steps {
            edit(&mut project.tracks[7].devices[0]);
            history.commit(&mut project, &selection, false, None);
            assert_eq!(history.entries().last().unwrap().label, label);
        }
        assert_eq!(history.entries().len(), 4);
        history.undo(&mut project, &mut selection);
        history.undo(&mut project, &mut selection);
        let device = &project.tracks[7].devices[0];
        assert!(device.folded && !device.modulators_folded);
        history.undo(&mut project, &mut selection);
        assert!(!project.tracks[7].devices[0].folded);
    }

    #[test]
    fn interacting_defers_commit() {
        let mut project = Project::demo();
        let selection = Selection::default();
        let mut history = History::start(&project, &selection, "Demo");
        for i in 0..5 {
            project.tracks[1].clips[0].start = i as f64;
            history.commit(&mut project, &selection, true, None);
        }
        assert_eq!(history.entries().len(), 1);
        history.commit(&mut project, &selection, false, None);
        assert_eq!(history.entries().len(), 2);
        assert_eq!(history.entries()[1].label, "Move Clip");
    }

    #[test]
    fn others_steps_are_noted_in_their_place_and_merge_as_ones_own() {
        let mut project = Project::demo();
        let mut selection = Selection::default();
        let mut history = History::start(&project, &selection, "Join");
        history.share();
        let volume = |v: &str| vec![Op::Set { path: vec!["project".into(), "tracks".into(), "track#2".into()], key: "volume".into(), old: None, new: Some(v.into()) }];
        let t = now_ms();
        history.hear(2, "Ben".into(), "Volume".into(), volume("0.1"), t);
        history.hear(2, "Ben".into(), "Volume".into(), volume("0.2"), t + 100);
        // Someone else's, and his later on, are steps of their own.
        history.hear(3, "Cleo".into(), "Volume".into(), volume("0.3"), t + 200);
        history.hear(2, "Ben".into(), "Volume".into(), volume("0.4"), t + 100 + MERGE_WINDOW);
        project.tempo = 99.0;
        history.commit(&mut project, &selection, false, None);
        history.hear(3, "Cleo".into(), "Add Note".into(), Vec::new(), t + 300);
        let theirs: Vec<(&str, &str)> = history.theirs().iter().map(|t| (t.by.as_str(), t.label.as_str())).collect();
        assert_eq!(theirs, [("Ben", "Volume"), ("Cleo", "Volume"), ("Ben", "Volume"), ("Cleo", "Add Note")]);
        assert!(matches!(&history.theirs()[0].ops[..], [Op::Set { new: Some(v), .. }] if v == "0.2"));
        assert_eq!(history.rows(), [Row::Mine(0), Row::Mine(1), Row::Theirs(0), Row::Theirs(1), Row::Theirs(2), Row::Mine(2), Row::Theirs(3)]);
        // What was done here is told once, as it was called, and only once shared.
        assert_eq!(history.told(), "Tempo");
        history.undo(&mut project, &mut selection);
        assert_eq!((history.told().as_str(), history.told().as_str()), ("Undo Tempo", ""));
        assert!(!history.can_undo(), "nothing before the project was shared");
    }

    #[test]
    fn history_survives_file_round_trip() {
        let mut project = Project::demo();
        let mut selection = Selection::default();
        let mut history = History::start(&project, &selection, "Demo");
        for (name, edit) in edits() {
            edit(&mut project, &mut selection);
            history.commit(&mut project, &selection, false, Some(name.to_string()));
        }
        history.undo(&mut project, &mut selection);
        let bytes = crate::file::to_bytes(&project, &selection, Some(&history)).unwrap();
        let loaded = crate::file::from_bytes(&bytes).unwrap();
        assert_eq!(loaded.project, project);
        assert_eq!(loaded.selection, selection);
        let saved = loaded.history.unwrap();
        assert_eq!(saved.entries, history.entries());
        assert_eq!(saved.cursor, history.cursor());
        let mut restored = History::restore(saved, &loaded.project, &loaded.selection);
        let (replayed, _) = restored.replay(history.cursor()).unwrap();
        assert_eq!(replayed, project);
        let (mut p, mut s) = (loaded.project.clone(), loaded.selection.clone());
        restored.redo(&mut p, &mut s);
        project.tempo = 97.5;
        assert_eq!(p.tempo, 97.5);
    }
}
