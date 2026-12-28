//! Loading presets into devices and saving them, and going back and forth over that.
//!
//! A built-in device is all in the project. A plugin is in a state of its own besides: loading a preset
//! puts it into another, which the step of the history tells with what the project shows of it, and
//! undoing the step puts it back. Others in the project are sent the state it ends up in, so the
//! preset itself, a file here, needn't be theirs.

use std::sync::Arc;
use std::time::Instant;

use super::App;
use crate::history::StateChange;
use crate::model::{Device, PluginFormat, PluginRef, Uid};
use crate::plugin::SETTLES;
use crate::presets::Preset;

/// What a device's preset menu asks for of a plugin, which it can't do from there.
#[derive(Clone, Debug)]
pub enum PresetRequest {
    Load(Box<Preset>),
    Save(String),
}

/// A plugin that was just put into a preset's state: it says what that did to its parameters over a
/// while, and may write its state down as it will stay only then. Until that is over the step of the
/// history isn't made.
pub(super) struct Settling {
    device: Uid,
    before: Arc<[u8]>,
    label: String,
    until: Instant,
}

/// Puts the plugin of a device into `state`, now or when it is loaded. The project says what state one
/// is in that isn't loaded, and an OFX plugin.
pub(super) fn put(id: Uid, plugin: &mut PluginRef, state: &Arc<[u8]>, plugins: &mut crate::plugin::Plugins, ofx: &mut crate::ofx::Rack) {
    if plugin.format == PluginFormat::Ofx || !plugins.loaded(id) {
        plugin.state = Some(state.clone());
    }
    match plugin.format {
        PluginFormat::Ofx => ofx.set_state(id, state),
        _ => plugins.set_state(id, state),
    }
}

impl App {
    fn device_of(&mut self, id: Uid) -> Option<&mut Device> {
        self.project.with_master_mut().flat_map(|t| &mut t.devices).find(|d| d.id == id)
    }

    /// Sets the device `id` to `preset`. Tells what of it the device doesn't have.
    pub(super) fn load_preset(&mut self, id: Uid, preset: &Preset) -> Result<Vec<String>, String> {
        self.settle_preset();
        let state = preset.state()?;
        let plugin = self.device_of(id).ok_or("no such device")?.plugin.clone();
        let label = format!("Load Preset {}", preset.name);
        let mut before = None;
        let mut settles = std::time::Duration::ZERO;
        if let (None, Some(origin)) = (&state, &preset.origin) {
            before = Some(self.audio.plugins.load_offered(id, origin)?.into());
            settles = SETTLES;
        } else if let (Some(mut plugin), Some(state)) = (plugin, state) {
            if plugin.format == PluginFormat::Ofx {
                before = Some(plugin.state.clone().unwrap_or_default());
                put(id, &mut plugin, &state, &mut self.audio.plugins, &mut self.video.ofx);
                self.device_of(id).ok_or("no such device")?.plugin = Some(plugin);
            } else {
                before = Some(self.audio.plugins.load_state(id, &state)?.into());
                settles = SETTLES;
            }
        }
        let infos = if settles.is_zero() { None } else { self.audio.plugins.rescan_params(id) };
        let track = self.project.with_master_mut().find(|t| t.devices.iter().any(|d| d.id == id)).ok_or("no such device")?;
        let unknown = track.with_params_by_name(id, |d| {
            let unknown = preset.apply(d);
            if let Some(infos) = &infos {
                crate::plugin::follow(d, infos);
            }
            unknown
        });
        self.settling = before.map(|before| Settling { device: id, before, label: label.clone(), until: Instant::now() + settles });
        self.session.action_label = Some(label);
        Ok(unknown.unwrap_or_default())
    }

    /// Keeps how the device `id` is set as a preset of the user's, which it is on then. Gives its file.
    pub(super) fn save_preset(&mut self, id: Uid, name: &str) -> Result<std::path::PathBuf, String> {
        self.settle_preset();
        let state = self.audio.plugins.state(id);
        if state.is_none() && self.audio.plugins.hangs() {
            return Err("the plugin doesn't answer".into());
        }
        let device = self.device_of(id).ok_or("no such device")?;
        let mut now = device.clone();
        if let (Some(plugin), Some(state)) = (&mut now.plugin, state) {
            plugin.state = Some(state.into());
        }
        let path = crate::presets::save(&now, name)?;
        device.preset = Some(name.trim().to_string());
        Ok(path)
    }

    /// Does what a plugin's preset menu asked for.
    pub(super) fn preset_requests(&mut self) {
        let Some((device, request)) = self.session.preset_request.take() else { return };
        let said = match request {
            PresetRequest::Load(preset) => self.load_preset(device, &preset).err().map(|e| format!("Couldn't load {}: {e}", preset.name)),
            PresetRequest::Save(name) => Some(match self.save_preset(device, &name) {
                Ok(_) => format!("Saved preset {}", name.trim()),
                Err(e) => format!("Couldn't save the preset: {e}"),
            }),
        };
        if let Some(said) = said {
            self.session.status = Some((said, Instant::now()));
        }
    }

    /// How long until the plugin that was put into a preset has settled, if one hasn't: until then
    /// what changes is part of loading it. One that has is noted for the step this frame makes.
    pub(super) fn preset_settles(&mut self) -> Option<std::time::Duration> {
        let settling = self.settling.as_ref()?;
        let left = settling.until.saturating_duration_since(Instant::now());
        if !left.is_zero() {
            return Some(left);
        }
        self.note_preset();
        None
    }

    fn note_preset(&mut self) {
        let Some(Settling { device: id, before, label, .. }) = self.settling.take() else { return };
        let live = self.audio.plugins.state(id).map(Arc::from);
        let Some(after) = self.device_of(id).and_then(|d| live.or(d.plugin.as_ref()?.state.clone())) else { return };
        if after != before {
            self.history.note_state(StateChange { device: id, before, after });
            self.tell_states([id]);
        }
        self.session.action_label = Some(label);
    }

    /// Makes loading a preset a step now, before something else is done.
    pub(super) fn settle_preset(&mut self) {
        if self.settling.is_some() {
            self.note_preset();
            let label = self.session.action_label.take();
            self.history.commit(&mut self.project, &self.session.selection, false, label);
        }
    }

    pub(super) fn undo(&mut self) {
        self.settle_preset();
        self.history.undo(&mut self.project, &mut self.session.selection);
        self.went();
    }

    pub(super) fn redo(&mut self) {
        self.settle_preset();
        self.history.redo(&mut self.project, &mut self.session.selection);
        self.went();
    }

    pub(super) fn go_to_step(&mut self, step: usize) -> Result<(), String> {
        self.settle_preset();
        self.history.jump(step, &mut self.project, &mut self.session.selection)?;
        self.went();
        Ok(())
    }

    /// Puts plugins into the states they had at the step the history went to.
    fn went(&mut self) {
        self.session.selection.prune(&self.project);
        let due = self.history.take_due();
        for (id, state) in &due {
            if let Some(plugin) = self.project.with_master_mut().flat_map(|t| &mut t.devices).find(|d| d.id == *id).and_then(|d| d.plugin.as_mut()) {
                put(*id, plugin, state, &mut self.audio.plugins, &mut self.video.ofx);
            }
        }
        self.tell_states(due.into_keys());
    }

    /// Has others in the project get the states these plugins are in.
    fn tell_states(&mut self, devices: impl IntoIterator<Item = Uid>) {
        if let Some(m) = &mut self.multiplayer {
            m.tell_states(devices);
        }
    }
}
