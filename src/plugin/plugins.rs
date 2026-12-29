//! The plugins as the rest of mms has them. On Windows they are on a thread of their own (`aside`), elsewhere on
//! mms's, where macOS has to have them: what is asked for is there at once then. In tests too.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

#[cfg(editors_inside)]
use super::Place;
#[cfg(windows)]
use super::aside::{self, Aside};
use super::offered::Origin;
use super::{Instance, ParamInfo, PluginEvent, PluginHost, PluginInfo, Process, Waker};
use crate::audio::dsp::PluginProcessor;
use crate::model::{Device, PluginFormat, Project, Uid};

pub struct Plugins {
    at: At,
    made: VecDeque<(Uid, Result<Device, String>)>,
}

enum At {
    /// On mms's own thread.
    Here(Box<PluginHost>),
    #[cfg(windows)]
    Aside(Box<Aside>),
}

/// What `$plugins` are in does `$do`, the same whichever it is.
macro_rules! both {
    ($plugins:expr, $host:ident => $do:expr) => {
        match &mut $plugins.at {
            At::Here($host) => $do,
            #[cfg(windows)]
            At::Aside($host) => $do,
        }
    };
    (ref $plugins:expr, $host:ident => $do:expr) => {
        match &$plugins.at {
            At::Here($host) => $do,
            #[cfg(windows)]
            At::Aside($host) => $do,
        }
    };
}

impl Plugins {
    pub fn new(waker: Waker) -> Self {
        #[cfg(windows)]
        if !cfg!(test) {
            return Self::aside(waker);
        }
        Self { at: At::Here(Box::new(PluginHost::new(waker))), made: VecDeque::new() }
    }

    #[cfg(windows)]
    pub fn aside(waker: Waker) -> Self {
        Self { at: At::Aside(Box::new(Aside::new(waker))), made: VecDeque::new() }
    }

    /// Whether the editor of a plugin device is in a window of mms's own (`ui::plugin_window`), which stands as
    /// its others do. Under Wayland, and of a plugin in a process of its own, it is in one of the system's.
    pub fn editor_inside(&self, id: Uid) -> bool {
        crate::platform::embeds_editors() && self.process(id) == Process::Shared
    }

    /// Has a device made of a plugin, as `id`: `next_made` gives it once the plugin is loaded.
    pub fn begin(&mut self, id: Uid, info: &PluginInfo) {
        let device = match &mut self.at {
            _ if info.format == PluginFormat::Ofx => crate::ofx::create_device(id, info),
            At::Here(host) => host.create_device(id, info),
            #[cfg(windows)]
            At::Aside(aside) => return aside.begin(id, info.clone()),
        };
        self.made.push_back((id, device));
    }

    /// The next device made that was begun, or why it couldn't be. One that isn't put in the project then is to
    /// be forgotten.
    pub fn next_made(&mut self) -> Option<(Uid, Result<Device, String>)> {
        self.made.pop_front().or_else(|| match &mut self.at {
            At::Here(_) => None,
            #[cfg(windows)]
            At::Aside(aside) => aside.next_made(),
        })
    }

    /// Lets go of a device that was begun and isn't wanted any more.
    pub fn forget(&mut self, id: Uid) {
        self.made.retain(|m| m.0 != id);
        match &mut self.at {
            At::Here(host) => host.unload(id),
            #[cfg(windows)]
            At::Aside(aside) => aside.forget(id),
        }
    }

    /// Whether the plugin of a device in the project is being loaded, and isn't heard yet.
    pub fn loading(&self, id: Uid) -> bool {
        let _ = id;
        match &self.at {
            At::Here(_) => false,
            #[cfg(windows)]
            At::Aside(aside) => aside.loading(id),
        }
    }

    /// Whether what is asked of the plugins would have to wait: one is loading, or hangs.
    pub fn busy(&self) -> bool {
        match &self.at {
            At::Here(_) => false,
            #[cfg(windows)]
            At::Aside(aside) => aside.busy(),
        }
    }

    /// Whether the plugins didn't answer when last asked, and what they said before was given for it.
    pub fn hangs(&self) -> bool {
        match &self.at {
            At::Here(_) => false,
            #[cfg(windows)]
            At::Aside(aside) => aside.hangs(),
        }
    }

    /// What went wrong that nothing waited to hear of.
    pub fn take_failed(&mut self) -> Vec<String> {
        match &mut self.at {
            At::Here(_) => Vec::new(),
            #[cfg(windows)]
            At::Aside(aside) => aside.take_failed(),
        }
    }

    /// Waits until all that was asked of the plugins is done; says whether it is, and not that one hangs.
    pub fn settle(&mut self) -> bool {
        match &mut self.at {
            At::Here(_) => true,
            #[cfg(windows)]
            At::Aside(aside) => aside.settle(),
        }
    }

    /// Why a device's plugin isn't there.
    pub fn error(&self, id: Uid) -> Option<&String> {
        match &self.at {
            At::Here(host) => host.errors.get(&id),
            #[cfg(windows)]
            At::Aside(aside) => aside.error(id),
        }
    }

    /// Where a plugin device runs.
    pub fn process(&self, id: Uid) -> Process {
        match &self.at {
            At::Here(host) => host.process(id),
            #[cfg(windows)]
            At::Aside(_) => Process::Shared,
        }
    }

    /// Whether a device's plugin process has crashed or hung.
    pub fn crashed(&self, id: Uid) -> bool {
        match &self.at {
            At::Here(host) => host.crashed(id),
            #[cfg(windows)]
            At::Aside(_) => false,
        }
    }

    /// Unloads a plugin (one that crashed, say) so it loads afresh, in the state it was last in.
    pub fn reload(&mut self, id: Uid) {
        both!(self, host => host.reload(id));
    }

    /// The plugins that need new processors, or have them now.
    pub fn take_reloads(&mut self) -> Vec<Uid> {
        both!(self, host => host.take_reloads())
    }

    /// Something changed that may have been why a plugin couldn't be loaded.
    pub fn retry(&mut self) {
        match &mut self.at {
            // Those are tried each time anyway.
            At::Here(_) => {}
            #[cfg(windows)]
            At::Aside(aside) => aside.retry(),
        }
    }

    /// The plugins waiting to be activated again: the engine leaves them out of what it plays
    /// until `processor` gives them a new processor.
    pub fn restarting(&self) -> Vec<Uid> {
        both!(ref self, host => host.restarting().collect())
    }

    /// Unloads the plugins no longer in `project`, and the ones whose place changed so they load
    /// again there. Says which moved: they need new processors.
    pub fn retain(&mut self, project: &Project, isolated: &[String]) -> Vec<Uid> {
        match &mut self.at {
            At::Here(host) => host.retain(project, isolated),
            #[cfg(windows)]
            At::Aside(aside) => {
                aside.retain(project);
                Vec::new()
            }
        }
    }

    /// The processor of `device`. None while it is being loaded, and then `take_reloads` says when it is there.
    pub fn processor(&mut self, device: &Device, sample_rate: f32) -> Option<Box<dyn PluginProcessor>> {
        both!(self, host => host.processor(device, sample_rate))
    }

    /// The latency a plugin device reported when it was last activated, in samples.
    pub fn latency(&self, id: Uid) -> u32 {
        both!(ref self, host => host.latency(id))
    }

    pub fn loaded(&self, id: Uid) -> bool {
        both!(ref self, host => host.loaded(id))
    }

    pub fn has_editor(&mut self, id: Uid) -> bool {
        both!(self, host => host.has_editor(id))
    }

    pub fn editor_open(&self, id: Uid) -> bool {
        both!(ref self, host => host.editor_open(id))
    }

    pub fn open_editor(&mut self, id: Uid, title: &str) -> Result<(), String> {
        both!(self, host => host.open_editor(id, title))
    }

    pub fn close_editor(&mut self, id: Uid) {
        both!(self, host => host.close_editor(id));
    }

    /// Closes the editors that `stays` doesn't say to keep, where they are in windows of mms's.
    pub fn close_editors(&mut self, stays: impl Fn(Uid) -> bool) {
        #[cfg(editors_inside)]
        self.editors_inside().into_iter().filter(|(id, ..)| !stays(*id)).for_each(|(id, ..)| self.close_editor(id));
        #[cfg(not(editors_inside))]
        let _ = stays;
    }

    /// The open editors that are in mms's window: how large each is in pixels, and whether that can be
    /// changed.
    #[cfg(editors_inside)]
    pub fn editors_inside(&self) -> Vec<(Uid, (u32, u32), bool)> {
        both!(ref self, host => host.editors_inside())
    }

    /// Puts an editor that is in mms's window somewhere in it, or hides it.
    #[cfg(editors_inside)]
    pub fn place_editor(&mut self, id: Uid, place: Option<Place>) {
        both!(self, host => host.place_editor(id, place));
    }

    /// Asks an editor in mms's window to be of this size, in pixels. The plugin may make it another.
    #[cfg(editors_inside)]
    pub fn resize_editor(&self, id: Uid, width: u32, height: u32) {
        both!(ref self, host => host.resize_editor(id, width, height));
    }

    /// Gives mms the keyboard, should an editor in its window have it.
    #[cfg(editors_inside)]
    pub fn take_keyboard(&self) {
        both!(ref self, host => host.take_keyboard());
    }

    /// Has mms get what is typed, and not the plugin that was clicked last.
    #[cfg(editors_inside)]
    pub fn keep_keys(&self, keep: bool) {
        match &self.at {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            At::Here(host) => host.keep_keys(keep),
            #[cfg(windows)]
            At::Here(_) => {}
            #[cfg(windows)]
            At::Aside(aside) => aside.keep_keys(keep),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn guest_has_keyboard(&self) -> bool {
        both!(ref self, host => host.guest_has_keyboard())
    }

    #[cfg(target_os = "linux")]
    pub fn typed(&self) -> Option<(eframe::egui::Modifiers, Vec<eframe::egui::Event>)> {
        both!(ref self, host => host.typed())
    }

    /// Whether an editor is what one sees at this place in mms's window, in pixels. On Windows the system
    /// knows that.
    #[cfg(target_os = "macos")]
    pub fn editor_at(&self, x: f32, y: f32) -> bool {
        both!(ref self, host => host.editor_at(x, y))
    }

    /// The editor in mms's window that was clicked last, since last asked.
    #[cfg(editors_inside)]
    pub fn take_clicked(&mut self) -> Option<Uid> {
        both!(self, host => host.take_clicked())
    }

    /// What the plugins have to say, and how soon to ask again.
    pub fn idle(&mut self) -> (Vec<(Uid, PluginEvent)>, Option<Duration>) {
        both!(self, host => host.idle())
    }

    pub fn push_params(&mut self, project: &Project, playhead: f64) {
        both!(self, host => host.push_params(project, playhead));
    }

    pub fn rescan_params(&mut self, id: Uid) -> Option<Vec<ParamInfo>> {
        both!(self, host => host.rescan_params(id))
    }

    pub fn with_states(&mut self, project: &Project) -> Project {
        both!(self, host => host.with_states(project))
    }

    /// The state a loaded plugin is in.
    pub fn state(&mut self, id: Uid) -> Option<Vec<u8>> {
        both!(self, host => host.state(id))
    }

    /// Puts a plugin into `state`, as someone else has it, now or when it loads. Its parameters
    /// take the project's values after it (see `push_params`), which are newer than it.
    pub fn set_state(&mut self, id: Uid, state: &Arc<[u8]>) {
        both!(self, host => host.set_state(id, state));
    }

    /// Puts a plugin into the state a preset has, and gives the one it was in.
    pub fn load_state(&mut self, id: Uid, state: &[u8]) -> Result<Vec<u8>, String> {
        both!(self, host => host.load_state(id, state))
    }

    /// Sets a plugin to one of the presets it offers, and gives the state it was in.
    pub fn load_offered(&mut self, id: Uid, preset: &Origin) -> Result<Vec<u8>, String> {
        both!(self, host => host.load_offered(id, preset))
    }

    /// Unloads every plugin, for a project going into the background. Says what state each was
    /// in, and the states of the plugins it was keeping for an undo, so `restore` can bring them back.
    pub fn unload_all(&mut self) -> HashMap<Uid, Arc<[u8]>> {
        self.made.clear();
        both!(self, host => host.unload_all())
    }

    /// The states `unload_all` gave, for the project coming back to the front: its plugins load in
    /// them as they are needed again.
    pub fn restore(&mut self, states: HashMap<Uid, Arc<[u8]>>) {
        both!(self, host => host.restore(states));
    }

    /// Loads the plugins of `project` once more, each in the state it is in, to be played apart from the song:
    /// to a file.
    pub fn apart(&mut self, project: &Project, sample_rate: f32) -> Apart {
        match &mut self.at {
            // They are loaded as they are asked for.
            At::Here(_) => {
                let _ = (project, sample_rate);
                Apart::Here(Vec::new())
            }
            #[cfg(windows)]
            At::Aside(aside) => Apart::Aside(aside.load_apart(project, sample_rate)),
        }
    }

    /// Has `processor` give those of `apart` from here to `end_apart`.
    pub fn begin_apart(&mut self, apart: &Apart) {
        match (&mut self.at, apart) {
            (At::Here(host), _) => host.begin_offline(),
            #[cfg(windows)]
            (At::Aside(aside), Apart::Aside(apart)) => aside.begin_apart(apart),
            #[cfg(windows)]
            _ => {}
        }
    }

    pub fn end_apart(&mut self, apart: &mut Apart) {
        match (&mut self.at, apart) {
            (At::Here(host), Apart::Here(instances)) => instances.append(&mut host.end_offline()),
            #[cfg(windows)]
            (At::Aside(aside), _) => aside.end_apart(),
            #[cfg(windows)]
            _ => {}
        }
    }

    /// The plugins themselves, which tests have on their own thread.
    #[cfg(test)]
    pub fn here(&mut self) -> &mut PluginHost {
        match &mut self.at {
            At::Here(host) => host,
            #[cfg(windows)]
            At::Aside(_) => panic!("the plugins are on another thread"),
        }
    }
}

/// Plugins loaded once more, to be kept for as long as what plays them does.
pub enum Apart {
    Here(Vec<Box<dyn Instance>>),
    #[cfg(windows)]
    Aside(aside::Apart),
}

impl Apart {
    /// How many are yet to load.
    pub fn left(&self) -> usize {
        match self {
            Self::Here(_) => 0,
            #[cfg(windows)]
            Self::Aside(apart) => apart.left(),
        }
    }

    /// Gives those on mms's thread their turn there, which one still loading may wait for. For as long as they play.
    pub fn idle(&mut self) {
        match self {
            Self::Here(instances) => instances.iter_mut().for_each(|i| _ = i.idle(&mut Vec::new())),
            #[cfg(windows)]
            Self::Aside(_) => {}
        }
    }

    /// Waits for them.
    pub fn wait(&self) {
        match self {
            Self::Here(_) => {}
            #[cfg(windows)]
            Self::Aside(apart) => apart.wait(),
        }
    }
}
