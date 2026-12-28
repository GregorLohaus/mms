//! Several projects open at once, one in each tab. The project in front lives in the app's own
//! fields and has the audio engine; the others wait in `Parked`, with their plugins unloaded.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::App;
use crate::history::History;
use crate::model::{Project, Shared, Uid};
use crate::session::{FileAction, ProjectRequest, ProjectTab, ProjectView};
use crate::ui::arranger::Arranger;
use crate::ui::editor::Editor;

use super::multiplayer::Multiplayer;

/// A project in a tab behind the one in front: everything it needs to come back as it was.
pub(super) struct Parked {
    project: Project,
    saved: Project,
    history: History,
    path: Option<PathBuf>,
    view: ProjectView,
    arranger: Arranger,
    editor: Editor,
    links: HashMap<Uid, Shared>,
    placed: HashMap<Uid, (usize, f64, f64)>,
    seen_jumps: u64,
    /// Its plugins' states when they were unloaded.
    plugins: HashMap<Uid, Arc<[u8]>>,
    name: Option<String>,
    pub(super) multiplayer: Option<Box<Multiplayer>>,
    warned: HashSet<String>,
}

impl Parked {
    fn dirty(&self) -> bool {
        let kept = self.path.is_none() && self.multiplayer.as_ref().is_some_and(|m| m.is_kept());
        !kept && self.project != self.saved
    }

    fn unfinished(&self) -> bool {
        self.dirty() || self.multiplayer.as_ref().is_some_and(|m| m.is_host() && !m.others().is_empty())
    }
}

fn name_of(path: Option<&Path>, name: Option<&str>) -> String {
    path.and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned()).or(name.map(String::from)).unwrap_or("Untitled".into())
}

impl App {
    /// Why the project in front can't go into the background just now, if it can't.
    pub(super) fn busy(&self) -> Option<&'static str> {
        if self.recorder.is_some() {
            Some("Stop recording first")
        } else if self.bounce.is_some() || !self.clip_renders.is_empty() {
            Some("Wait for the bounce to finish first")
        } else {
            None
        }
    }

    /// Takes the project in front out of the app's fields, unloading its plugins; an empty
    /// project stands in until another is put in front.
    fn park(&mut self) -> Parked {
        self.settle_preset();
        let plugins = self.audio.swap_project(HashMap::new());
        self.video.ofx.unload_all();
        let blank = Project::empty();
        Parked {
            history: std::mem::replace(&mut self.history, History::start(&blank, &Default::default(), "")),
            saved: std::mem::replace(&mut self.saved, blank.clone()),
            project: std::mem::replace(&mut self.project, blank),
            path: self.path.take(),
            view: self.session.park(),
            arranger: std::mem::take(&mut self.arranger),
            editor: std::mem::take(&mut self.editor),
            links: std::mem::take(&mut self.links),
            placed: std::mem::take(&mut self.placed),
            seen_jumps: self.seen_jumps,
            plugins,
            name: self.name.take(),
            multiplayer: self.multiplayer.take(),
            warned: std::mem::take(&mut self.warned),
        }
    }

    fn unpark(&mut self, parked: Parked) {
        self.audio.swap_project(parked.plugins);
        self.project = parked.project;
        self.saved = parked.saved;
        self.history = parked.history;
        self.path = parked.path;
        self.session.unpark(parked.view);
        self.arranger = parked.arranger;
        self.editor = parked.editor;
        self.links = parked.links;
        self.placed = parked.placed;
        self.seen_jumps = parked.seen_jumps;
        self.name = parked.name;
        self.multiplayer = parked.multiplayer;
        self.take_seat();
        self.warned = parked.warned;
        self.missing_for = None;
    }

    /// Brings tab `index` to the front.
    pub(super) fn show_project(&mut self, index: usize) -> Result<(), String> {
        if index >= self.parked.len() {
            return Err(format!("no project {}", index.wrapping_add(1)));
        }
        if index == self.front {
            return Ok(());
        }
        if let Some(why) = self.busy() {
            return Err(why.into());
        }
        let parked = self.park();
        let next = self.parked[index].take().expect("a tab behind the front one is parked");
        self.parked[self.front] = Some(Box::new(parked));
        self.front = index;
        self.unpark(*next);
        Ok(())
    }

    /// Makes room for a project opened from a file: a tab of its own, unless the one in front is
    /// an untouched project with no file, which gives way to it. The caller fills it.
    pub(super) fn make_room(&mut self) -> Result<(), String> {
        if self.path.is_none() && self.multiplayer.is_none() && !self.dirty() && self.history.entries().len() <= 1 {
            self.audio.swap_project(HashMap::new());
            self.video.ofx.unload_all();
            return Ok(());
        }
        self.add_tab()
    }

    /// Adds a tab after the one in front and brings it forward. The caller fills it.
    pub(super) fn add_tab(&mut self) -> Result<(), String> {
        if let Some(why) = self.busy() {
            return Err(why.into());
        }
        let parked = self.park();
        self.parked[self.front] = Some(Box::new(parked));
        self.front += 1;
        self.parked.insert(self.front, None);
        Ok(())
    }

    /// The tab showing `path`, if it is open.
    pub(super) fn tab_of(&self, path: &Path) -> Option<usize> {
        if self.path.as_deref() == Some(path) {
            return Some(self.front);
        }
        self.parked.iter().position(|p| p.as_ref().is_some_and(|p| p.path.as_deref() == Some(path)))
    }

    /// Closes the project in front without asking, bringing its neighbour forward; the last one
    /// open gives way to a new project.
    pub(super) fn close_front(&mut self) {
        self.settling = None;
        if self.parked.len() == 1 {
            self.audio.swap_project(HashMap::new());
            self.video.ofx.unload_all();
            self.new_document();
            return;
        }
        // Its plugins are unloaded with nothing kept, and the neighbour's come in.
        self.video.ofx.unload_all();
        self.parked.remove(self.front);
        self.front = self.front.min(self.parked.len() - 1);
        let next = self.parked[self.front].take().expect("a tab behind the front one is parked");
        self.unpark(*next);
    }

    /// Whether any open project has unsaved changes, or others in it who would lose it.
    pub(super) fn any_unfinished(&self) -> bool {
        self.dirty() || !self.guests().is_empty() || self.parked.iter().flatten().any(|p| p.unfinished())
    }

    /// Brings forward the first of those, so Quit can ask about it.
    pub(super) fn show_first_unfinished(&mut self) {
        if self.dirty() || !self.guests().is_empty() {
            return;
        }
        if let Some(index) = self.parked.iter().position(|p| p.as_ref().is_some_and(|p| p.unfinished())) {
            let _ = self.show_project(index);
        }
    }

    /// The tabs as the bar shows them.
    pub(super) fn project_tabs(&self) -> Vec<ProjectTab> {
        self.parked
            .iter()
            .map(|p| match p {
                Some(p) => ProjectTab { name: name_of(p.path.as_deref(), p.name.as_deref()), path: p.path.clone(), dirty: p.dirty() },
                None => ProjectTab { name: self.display_name(), path: self.path.clone(), dirty: self.dirty() },
            })
            .collect()
    }

    /// Carries out what the tabs asked for.
    pub(super) fn project_requests(&mut self, ctx: &eframe::egui::Context) {
        let result = match self.session.project_request.take() {
            Some(ProjectRequest::Show(index)) => self.show_project(index),
            Some(ProjectRequest::Close(index)) => self.show_project(index).map(|()| self.request(ctx, FileAction::Close)),
            None => Ok(()),
        };
        if let Err(e) = result {
            self.session.status = Some((e, std::time::Instant::now()));
        }
        self.session.projects = self.project_tabs();
        self.session.front_project = self.front;
    }
}
