//! A person's copy of the project in a room.

use std::collections::{HashMap, VecDeque};

use super::wire::{Said, Told};
use super::{personal, shareable};
use crate::changes::{Op, apply, diff, turn};
use crate::file::xml::Element;
use crate::history::{self, History, describe, merge, mergeable};
use crate::model::Project;
use crate::session::Selection;

/// How many changes are on their way to the room at most. Those made meanwhile go as one when there
/// is room again, so a knob turned over a slow connection doesn't leave a queue behind.
const ON_THE_WAY: usize = 4;

/// A change someone else made, which the history here hasn't noted yet.
struct Heard {
    seat: u8,
    by: String,
    label: String,
    ops: Vec<Op>,
    time: u64,
}

pub struct Copy {
    /// The project as the room has it, as far as it has told.
    room: Element,
    /// What was done here that the room hasn't confirmed, in order, and what its steps are called.
    pending: VecDeque<(Vec<Op>, String)>,
    /// The project as it was here last, from either.
    here: Element,
    /// The room has told of something the project here hasn't got.
    behind: bool,
    /// The history's revision that `here` is.
    seen: Option<u64>,
    /// What others did that the project here hasn't got.
    heard: Vec<Heard>,
    /// Who is in the room, by their seats.
    names: HashMap<u8, String>,
}

impl Copy {
    pub fn new(room: Element) -> Self {
        Self { here: room.clone(), room, pending: VecDeque::new(), behind: false, seen: None, heard: Vec::new(), names: HashMap::new() }
    }

    /// The room told something. Gives what to say to it in turn.
    pub fn hear(&mut self, told: &Told) -> Option<Said> {
        match told {
            Told::Change { by, ops, label } => {
                self.done_there(ops);
                let label = if label.is_empty() { describe(ops, &self.room) } else { label.clone() };
                let time = history::now_ms();
                // Each frame of a knob turned over there doesn't wait here on its own.
                match self.heard.last_mut() {
                    Some(last) if last.seat == *by && last.label == label && time.saturating_sub(last.time) < history::MERGE_WINDOW && mergeable(&last.ops, ops) => {
                        merge(&mut last.ops, ops.clone());
                        last.time = time;
                    }
                    _ => {
                        let name = self.names.get(by).cloned().unwrap_or_else(|| "Someone".into());
                        self.heard.push(Heard { seat: *by, by: name, label, ops: ops.clone(), time });
                    }
                }
            }
            Told::People(people) => self.names = people.iter().map(|p| (p.seat, p.name.clone())).collect(),
            // The room has the oldest change that was on its way, and put `fixes` right after it.
            Told::Taken(fixes) => {
                if let Some((ops, _)) = self.pending.pop_front() {
                    apply(&mut self.room, &ops);
                }
                if !fixes.is_empty() {
                    self.done_there(fixes);
                }
            }
            // It didn't take that change, so it goes here too.
            Told::Refused(_) => {
                self.pending.pop_front();
                self.behind = true;
            }
            // Back after the connection was lost. What the room hadn't confirmed goes there again:
            // if it did get there, it changes nothing the second time.
            Told::Welcome(welcome) => {
                self.room = welcome.doc.clone();
                self.behind = true;
                let (unsure, labels): (Vec<Vec<Op>>, Vec<String>) = self.pending.drain(..).unzip();
                let unsure: Vec<Op> = unsure.into_iter().flatten().collect();
                if !unsure.is_empty() {
                    let label = labels.into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>().join(", ");
                    self.pending.push_back((unsure.clone(), label.clone()));
                    return Some(Said::Change { ops: unsure, label });
                }
            }
            Told::State(_) | Told::Cursor { .. } | Told::Want(_) | Told::Reported(_) | Told::Notice { .. } => {}
        }
        None
    }

    fn done_there(&mut self, ops: &[Op]) {
        apply(&mut self.room, ops);
        self.behind = true;
    }

    /// Gives what was done here since the last time, for the room, and takes in what others did,
    /// unless it is to `wait`. Neither while too much is on its way to the room already.
    pub fn sync(&mut self, history: &mut History, project: &mut Project, selection: &mut Selection, wait: bool) -> Result<Option<Said>, String> {
        let news = self.behind && !wait;
        if self.pending.len() >= ON_THE_WAY || (!news && self.seen == Some(history.revision())) {
            return Ok(None);
        }
        let ops = shareable(turn(&mut self.here, history.doc(), personal));
        let label = history.told();
        if !ops.is_empty() {
            self.pending.push_back((ops.clone(), label.clone()));
        }
        if news {
            self.behind = false;
            self.here = self.room.clone();
            for (ops, _) in &self.pending {
                apply(&mut self.here, ops);
            }
            let news = diff(history.doc().clone(), &self.here, personal);
            history.take_in(project, selection, |doc| apply(doc, &news))?;
            for heard in self.heard.drain(..) {
                history.hear(heard.seat, heard.by, heard.label, heard.ops, heard.time);
            }
        }
        self.seen = Some(history.revision());
        Ok((!ops.is_empty()).then_some(Said::Change { ops, label }))
    }

    /// The project as the room has it, as far as it has told.
    pub fn room(&self) -> &Element {
        &self.room
    }

    /// Whether the room has confirmed all that was done here, and it has been told all here.
    #[cfg(test)]
    pub fn is_quiet(&self) -> bool {
        self.pending.is_empty() && !self.behind
    }
}
