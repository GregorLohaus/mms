use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::file::xml::Element;
use crate::file::{document, read_document};
use crate::model::{Project, Uid};
use crate::session::Selection;

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Set {
        path: Vec<u32>,
        key: String,
        old: Option<String>,
        new: Option<String>,
    },
    Insert {
        path: Vec<u32>,
        index: u32,
        element: Element,
    },
    Remove {
        path: Vec<u32>,
        index: u32,
        element: Element,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub label: String,
    pub time: u64,
    pub ops: Vec<Op>,
    pub parent: usize,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn key(el: &Element, ordinal: &mut HashMap<String, usize>) -> String {
    match el.get("id") {
        Some(id) => format!("{}#{}", el.name, id),
        None => {
            let n = ordinal.entry(el.name.clone()).or_insert(0);
            *n += 1;
            format!("{}@{}", el.name, *n - 1)
        }
    }
}

fn keys(children: &[Element]) -> Vec<String> {
    let mut ordinal = HashMap::new();
    children.iter().map(|c| key(c, &mut ordinal)).collect()
}

fn diff_into(a: &Element, b: &Element, path: &mut Vec<u32>, ops: &mut Vec<Op>) {
    for (k, old) in &a.attrs {
        let new = b.get(k);
        if new != Some(old.as_str()) {
            ops.push(Op::Set {
                path: path.clone(),
                key: k.clone(),
                old: Some(old.clone()),
                new: new.map(str::to_string),
            });
        }
    }
    for (k, new) in &b.attrs {
        if a.get(k).is_none() {
            ops.push(Op::Set {
                path: path.clone(),
                key: k.clone(),
                old: None,
                new: Some(new.clone()),
            });
        }
    }
    if a.children == b.children {
        return;
    }
    let a_keys = keys(&a.children);
    let b_keys = keys(&b.children);
    let mut current: Vec<(String, Element)> = a_keys.into_iter().zip(a.children.iter().cloned()).collect();
    for i in (0..current.len()).rev() {
        if !b_keys.contains(&current[i].0) {
            let (_, element) = current.remove(i);
            ops.push(Op::Remove {
                path: path.clone(),
                index: i as u32,
                element,
            });
        }
    }
    for (i, (bk, child)) in b_keys.iter().zip(&b.children).enumerate() {
        let found = current[i..].iter().position(|(k, _)| k == bk).map(|j| j + i);
        match found {
            Some(j) => {
                if j != i {
                    let (k, element) = current.remove(j);
                    ops.push(Op::Remove {
                        path: path.clone(),
                        index: j as u32,
                        element: element.clone(),
                    });
                    ops.push(Op::Insert {
                        path: path.clone(),
                        index: i as u32,
                        element: element.clone(),
                    });
                    current.insert(i, (k, element));
                }
                path.push(i as u32);
                diff_into(&current[i].1, child, path, ops);
                path.pop();
                current[i].1 = child.clone();
            }
            None => {
                ops.push(Op::Insert {
                    path: path.clone(),
                    index: i as u32,
                    element: child.clone(),
                });
                current.insert(i, (bk.clone(), child.clone()));
            }
        }
    }
}

pub fn diff(a: &Element, b: &Element) -> Vec<Op> {
    let mut ops = Vec::new();
    diff_into(a, b, &mut Vec::new(), &mut ops);
    ops
}

fn node_mut<'a>(root: &'a mut Element, path: &[u32]) -> Result<&'a mut Element, String> {
    let mut node = root;
    for &i in path {
        node = node
            .children
            .get_mut(i as usize)
            .ok_or_else(|| format!("history path {path:?} is invalid"))?;
    }
    Ok(node)
}

fn node<'a>(root: &'a Element, path: &[u32]) -> Option<&'a Element> {
    let mut node = root;
    for &i in path {
        node = node.children.get(i as usize)?;
    }
    Some(node)
}

fn set_attr(el: &mut Element, key: &str, value: Option<&String>) {
    match (el.attrs.iter().position(|(k, _)| k == key), value) {
        (Some(i), Some(v)) => el.attrs[i].1 = v.clone(),
        (Some(i), None) => {
            el.attrs.remove(i);
        }
        (None, Some(v)) => el.attrs.push((key.to_string(), v.clone())),
        (None, None) => {}
    }
}

pub fn apply(doc: &mut Element, op: &Op, forward: bool) -> Result<(), String> {
    match op {
        Op::Set { path, key, old, new } => {
            set_attr(node_mut(doc, path)?, key, if forward { new.as_ref() } else { old.as_ref() });
        }
        Op::Insert { path, index, element } | Op::Remove { path, index, element } => {
            let insert = matches!(op, Op::Insert { .. }) == forward;
            let parent = node_mut(doc, path)?;
            let index = *index as usize;
            if insert {
                if index > parent.children.len() {
                    return Err("history insert out of range".into());
                }
                parent.children.insert(index, element.clone());
            } else {
                if index >= parent.children.len() {
                    return Err("history remove out of range".into());
                }
                parent.children.remove(index);
            }
        }
    }
    Ok(())
}

fn path_of(op: &Op) -> &[u32] {
    match op {
        Op::Set { path, .. } | Op::Insert { path, .. } | Op::Remove { path, .. } => path,
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { one.to_string() } else { format!("{n} {many}") }
}

fn titled(name: &str) -> String {
    let mut c = name.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
}

pub fn describe(ops: &[Op], before: &Element, after: &Element) -> String {
    let selection_index = after.children.iter().position(|c| c.name == "selection").map(|i| i as u32);
    let content: Vec<&Op> = ops
        .iter()
        .filter(|op| path_of(op).first().copied() != selection_index || selection_index.is_none())
        .collect();
    if content.is_empty() {
        return "Select".into();
    }
    let count = |f: &dyn Fn(&Op) -> bool| content.iter().filter(|op| f(op)).count();
    let element_name = |op: &Op| match op {
        Op::Insert { element, .. } | Op::Remove { element, .. } => element.name.clone(),
        Op::Set { path, .. } => node(after, path).or_else(|| node(before, path)).map_or(String::new(), |e| e.name.clone()),
    };
    for (kind, verb) in [("insert", "Add"), ("remove", "Delete")] {
        let matching: Vec<&&Op> = content
            .iter()
            .filter(|op| matches!((kind, op), ("insert", Op::Insert { .. }) | ("remove", Op::Remove { .. })))
            .collect();
        let inserted = content.iter().any(|op| matches!(op, Op::Insert { .. }));
        let removed = content.iter().any(|op| matches!(op, Op::Remove { .. }));
        if matching.is_empty() || (inserted && removed && kind == "remove") {
            continue;
        }
        let first = element_name(matching[0]);
        let n = matching.iter().filter(|op| element_name(op) == first).count();
        if inserted && removed && n * 2 == content.iter().filter(|op| !matches!(op, Op::Set { .. })).count() {
            return format!("Reorder {}", titled(&first));
        }
        return match (first.as_str(), matching[0]) {
            ("device", Op::Insert { element, .. }) | ("device", Op::Remove { element, .. }) => {
                format!("{verb} {}", element.get("type").unwrap_or("Device"))
            }
            ("note", _) => format!("{verb} {}", plural(n, "Note", "Notes")),
            ("clip", _) => format!("{verb} {}", plural(n, "Clip", "Clips")),
            ("track", _) => format!("{verb} {}", plural(n, "Track", "Tracks")),
            ("point", _) => format!("{verb} Automation {}", plural(n, "Point", "Points")),
            ("lane", _) => format!("{verb} Automation Lane"),
            ("root", _) => format!("{verb} Browser Folder"),
            ("warp", _) => format!("{verb} {}", plural(n, "Stretch Marker", "Stretch Markers")),
            (other, _) => format!("{verb} {}", titled(other)),
        };
    }
    let Some(Op::Set { path, key, new, .. }) = content.first().copied() else {
        return "Edit".into();
    };
    let el = node(after, path).or_else(|| node(before, path));
    let name = el.map_or("", |e| e.name.as_str());
    let n = count(&|op: &Op| matches!(op, Op::Set { key: k, .. } if k == key));
    match (name, key.as_str()) {
        ("clip", "start") => format!("Move {}", plural(n, "Clip", "Clips")),
        ("clip", "length") | ("clip", "offset") => format!("Resize {}", plural(n.min(content.len()), "Clip", "Clips")),
        ("clip", "muted") => "Mute Clip".into(),
        ("clip", "name") => "Rename Clip".into(),
        ("clip", "media") => "Set Media".into(),
        ("clip", "stretch") => "Stretch Mode".into(),
        ("clip", "picture") => "Picture Mode".into(),
        ("warp", _) => "Move Stretch Marker".into(),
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
        ("track", "arm") => "Arm".into(),
        ("track", "color") | ("clip", "color") => "Change Color".into(),
        ("track", "height") => "Track Height".into(),
        ("track", "automationOpen") => "Toggle Automation".into(),
        ("track", "ownProcess") => "Plugin Process".into(),
        ("device", "enabled") => "Toggle Device".into(),
        ("device", "folded") => format!("{} {}", if new.as_deref() == Some("true") { "Fold" } else { "Unfold" }, el.and_then(|e| e.get("type")).unwrap_or("Device")),
        ("device", "modulatorsFolded") => if new.as_deref() == Some("true") { "Fold Modulators" } else { "Unfold Modulators" }.into(),
        ("point", _) => "Edit Automation".into(),
        ("project", "tempo") => "Tempo".into(),
        ("project", "beatsPerBar") => "Time Signature".into(),
        ("project", "loopStart") | ("project", "loopEnd") => "Set Loop".into(),
        ("settings", _) | ("root", _) => "Change Settings".into(),
        _ => format!("Edit {}", titled(name)),
    }
}

fn mergeable(a: &Entry, b: &[Op]) -> bool {
    let sets = |ops: &[Op]| -> Option<Vec<(Vec<u32>, String)>> {
        ops.iter()
            .map(|op| match op {
                Op::Set { path, key, .. } => Some((path.clone(), key.clone())),
                _ => None,
            })
            .collect()
    };
    match (sets(&a.ops), sets(b)) {
        (Some(x), Some(y)) => {
            let mut x = x;
            let mut y = y;
            x.sort();
            y.sort();
            x == y
        }
        _ => false,
    }
}

pub struct History {
    entries: Vec<Entry>,
    cursor: usize,
    active: HashMap<usize, usize>,
    doc: Element,
    stable: (Project, Selection),
    merge_window: u64,
    jumps: u64,
}

pub fn base() -> Element {
    document(&Project::empty(), &Selection::default(), false)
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

impl History {
    pub fn start(project: &Project, selection: &Selection, label: &str) -> Self {
        let doc = document(project, selection, false);
        let ops = diff(&base(), &doc);
        let entries = if ops.is_empty() {
            Vec::new()
        } else {
            vec![Entry {
                label: label.into(),
                time: now_ms(),
                ops,
                parent: 0,
            }]
        };
        Self {
            cursor: entries.len(),
            active: if entries.is_empty() { HashMap::new() } else { HashMap::from([(0, 1)]) },
            entries,
            doc,
            stable: (project.clone(), selection.clone()),
            merge_window: 1500,
            jumps: 0,
        }
    }

    pub fn restore(entries: Vec<Entry>, cursor: usize, project: &Project, selection: &Selection) -> Self {
        let mut active = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            active.insert(e.parent, i + 1);
        }
        let cursor = cursor.min(entries.len());
        let mut history = Self {
            cursor,
            active,
            entries,
            doc: document(project, selection, false),
            stable: (project.clone(), selection.clone()),
            merge_window: 1500,
            jumps: 0,
        };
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

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn commit(&mut self, project: &Project, selection: &Selection, interacting: bool, label: Option<String>) {
        if interacting || (self.stable.0 == *project && self.stable.1 == *selection) {
            return;
        }
        self.stable = (project.clone(), selection.clone());
        let next = document(project, selection, false);
        let ops = diff(&self.doc, &next);
        if ops.is_empty() {
            self.doc = next;
            return;
        }
        let label = label.unwrap_or_else(|| describe(&ops, &self.doc, &next));
        let time = now_ms();
        let merge = self.cursor > 0
            && self.cursor == self.entries.len()
            && self.entries.last().is_some_and(|last| {
                last.label == label && time.saturating_sub(last.time) < self.merge_window && mergeable(last, &ops)
            });
        if merge {
            let last = self.entries.last_mut().unwrap();
            for op in ops {
                if let Op::Set { path, key, new, .. } = op
                    && let Some(Op::Set { new: target, .. }) = last
                        .ops
                        .iter_mut()
                        .find(|o| matches!(o, Op::Set { path: p, key: k, .. } if *p == path && *k == key))
                {
                    *target = new;
                }
            }
            last.time = time;
            last.ops.retain(|op| !matches!(op, Op::Set { old, new, .. } if old == new));
            if last.ops.is_empty() {
                let parent = last.parent;
                self.entries.pop();
                self.active.retain(|_, c| *c <= self.entries.len());
                self.cursor = parent;
                self.doc = next;
                return;
            }
        } else {
            self.entries.push(Entry { label, time, ops, parent: self.cursor });
            self.active.insert(self.cursor, self.entries.len());
        }
        self.cursor = self.entries.len();
        self.doc = next;
    }

    fn rebuild(&mut self, project: &mut Project, selection: &mut Selection) -> Result<(), String> {
        let (mut p, s) = read_document(&self.doc)?;
        carry_states(&mut p, project);
        *project = p;
        *selection = s;
        self.stable = (project.clone(), selection.clone());
        Ok(())
    }

    pub fn jump(&mut self, target: usize, project: &mut Project, selection: &mut Selection) -> Result<(), String> {
        let target = target.min(self.entries.len());
        if target == self.cursor {
            return Ok(());
        }
        let up = self.ancestry(self.cursor);
        let down = self.ancestry(target);
        let common = *up.iter().find(|p| down.contains(p)).unwrap_or(&0);
        let mut doc = self.doc.clone();
        for &position in up.iter().take_while(|p| **p != common) {
            for op in self.entries[position - 1].ops.iter().rev() {
                apply(&mut doc, op, false)?;
            }
        }
        let descent: Vec<usize> = down.iter().take_while(|p| **p != common).copied().collect();
        for &position in descent.iter().rev() {
            for op in &self.entries[position - 1].ops {
                apply(&mut doc, op, true)?;
            }
            self.active.insert(self.entries[position - 1].parent, position);
        }
        self.doc = doc;
        self.cursor = target;
        self.jumps += 1;
        self.rebuild(project, selection)
    }

    pub fn jumps(&self) -> u64 {
        self.jumps
    }

    pub fn undo(&mut self, project: &mut Project, selection: &mut Selection) {
        if let Some(parent) = self.parent_of(self.cursor) {
            let _ = self.jump(parent, project, selection);
        }
    }

    pub fn redo(&mut self, project: &mut Project, selection: &mut Selection) {
        if let Some(child) = self.redo_target() {
            let _ = self.jump(child, project, selection);
        }
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.redo_target().is_some()
    }

    pub fn replay(&self, upto: usize) -> Result<(Project, Selection), String> {
        let mut doc = base();
        for &position in self.ancestry(upto.min(self.entries.len())).iter().rev().skip(1) {
            for op in &self.entries[position - 1].ops {
                apply(&mut doc, op, true)?;
            }
        }
        read_document(&doc)
    }
}

pub fn op_summary(op: &Op) -> String {
    match op {
        Op::Set { path, key, old, new } => format!(
            "set {} {key}: {} -> {}",
            path_string(path),
            old.as_deref().unwrap_or("-"),
            new.as_deref().unwrap_or("-")
        ),
        Op::Insert { path, index, element } => format!("insert {} [{index}] <{}>", path_string(path), element.name),
        Op::Remove { path, index, element } => format!("remove {} [{index}] <{}>", path_string(path), element.name),
    }
}

fn path_string(path: &[u32]) -> String {
    path.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(".")
}

fn parse_path(s: &str) -> Result<Vec<u32>, String> {
    if s.is_empty() {
        return Ok(Vec::new());
    }
    s.split('.').map(|p| p.parse().map_err(|_| format!("bad path {s}"))).collect()
}

pub fn to_element(history: &History) -> Element {
    Element::new("history")
        .attr("version", 1)
        .attr("cursor", history.cursor)
        .children(history.entries.iter().map(|e| {
            Element::new("entry")
                .attr("label", &e.label)
                .attr("parent", e.parent)
                .attr("time", e.time)
                .children(e.ops.iter().map(|op| match op {
                    Op::Set { path, key, old, new } => Element::new("set")
                        .attr("path", path_string(path))
                        .attr("key", key)
                        .attr_opt("old", old.as_ref())
                        .attr_opt("new", new.as_ref()),
                    Op::Insert { path, index, element } => Element::new("insert")
                        .attr("path", path_string(path))
                        .attr("index", index)
                        .child(element.clone()),
                    Op::Remove { path, index, element } => Element::new("remove")
                        .attr("path", path_string(path))
                        .attr("index", index)
                        .child(element.clone()),
                }))
        }))
}

pub fn from_element(el: &Element) -> Result<(Vec<Entry>, usize), String> {
    let mut entries = Vec::new();
    for (i, e) in el.all("entry").enumerate() {
        let mut ops = Vec::new();
        for o in &e.children {
            let path = parse_path(o.get("path").unwrap_or_default())?;
            ops.push(match o.name.as_str() {
                "set" => Op::Set {
                    path,
                    key: o.req("key")?.to_string(),
                    old: o.get("old").map(str::to_string),
                    new: o.get("new").map(str::to_string),
                },
                "insert" | "remove" => {
                    let index = o.parse("index")?;
                    let element = o.children.first().cloned().ok_or("history op without element")?;
                    if o.name == "insert" {
                        Op::Insert { path, index, element }
                    } else {
                        Op::Remove { path, index, element }
                    }
                }
                other => return Err(format!("unknown history op {other}")),
            });
        }
        entries.push(Entry {
            label: e.get("label").unwrap_or("Edit").to_string(),
            time: e.parse_or("time", 0)?,
            ops,
            parent: e.parse_or("parent", i)?.min(i),
        });
    }
    let cursor = el.parse_or("cursor", entries.len())?;
    Ok((entries, cursor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ClipKind, Device, Note};

    type Edit = Box<dyn Fn(&mut Project, &mut Selection)>;

    fn edits() -> Vec<(&'static str, Edit)> {
        vec![
            ("select", Box::new(|p, s| s.clips = [p.tracks[1].clips[0].id].into())),
            ("move", Box::new(|p, _| p.tracks[1].clips[0].start += 4.0)),
            ("resize", Box::new(|p, _| p.tracks[7].clips[0].length = 3.0)),
            ("add track", Box::new(|p, _| {
                p.add_track("Extra");
            })),
            ("reorder", Box::new(|p, _| p.tracks.swap(0, 2))),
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
            history.commit(&project, &selection, false, Some(name.to_string()));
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
        history.commit(&project, &selection, false, None);
        history.undo(&mut project, &mut selection);
        project.tempo = 90.0;
        history.commit(&project, &selection, false, None);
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
        let (entries, cursor) = from_element(&to_element(&history)).unwrap();
        let restored = History::restore(entries, cursor, &project, &selection);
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
            history.commit(&project, &selection, false, None);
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
            history.commit(&project, &selection, false, None);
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
            history.commit(&project, &selection, true, None);
        }
        assert_eq!(history.entries().len(), 1);
        history.commit(&project, &selection, false, None);
        assert_eq!(history.entries().len(), 2);
        assert_eq!(history.entries()[1].label, "Move Clip");
    }

    #[test]
    fn history_survives_file_round_trip() {
        let mut project = Project::demo();
        let mut selection = Selection::default();
        let mut history = History::start(&project, &selection, "Demo");
        for (name, edit) in edits() {
            edit(&mut project, &mut selection);
            history.commit(&project, &selection, false, Some(name.to_string()));
        }
        history.undo(&mut project, &mut selection);
        let bytes = crate::file::to_bytes(&project, &selection, Some(&history)).unwrap();
        let loaded = crate::file::from_bytes(&bytes).unwrap();
        assert_eq!(loaded.project, project);
        assert_eq!(loaded.selection, selection);
        let (entries, cursor) = loaded.history.unwrap();
        assert_eq!(entries, history.entries());
        assert_eq!(cursor, history.cursor());
        let mut restored = History::restore(entries, cursor, &loaded.project, &loaded.selection);
        let (replayed, _) = restored.replay(cursor).unwrap();
        assert_eq!(replayed, project);
        let (mut p, mut s) = (loaded.project.clone(), loaded.selection.clone());
        restored.redo(&mut p, &mut s);
        project.tempo = 97.5;
        assert_eq!(p.tempo, 97.5);
    }
}
