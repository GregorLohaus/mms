//! A plugin of the tests' own: one parameter, and a patch only its state tells.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::offered::{Offered, Origin};
use super::{Desktop, Editor, Instance, ParamInfo, PluginEvent, PluginHost, Process};
use crate::audio::dsp::{Block, Context, NoteOn, PluginProcessor};
use crate::model::{Device, PluginFormat, PluginRef, Uid};

#[derive(Clone, PartialEq, Debug)]
pub struct Sound {
    pub cutoff: f64,
    pub patch: String,
}

/// What a test holds of a plugin it has loaded.
#[derive(Clone)]
pub struct Fake {
    pub sound: Arc<Mutex<Sound>>,
    /// What it has yet to say.
    pub says: Arc<Mutex<Vec<PluginEvent>>>,
}

/// The presets it offers.
const PROGRAMS: [&str; 3] = ["Warm Pad", "Glass Bell", "Sub Bass"];

pub fn state(cutoff: f64, patch: &str) -> Vec<u8> {
    format!("{cutoff} {patch}").into_bytes()
}

/// Loads one called `id` for the device `uid` of `host`.
pub fn load(host: &mut PluginHost, uid: Uid, format: PluginFormat, id: &str) -> (Device, Fake) {
    let fake = Fake { sound: Arc::new(Mutex::new(Sound { cutoff: 0.5, patch: "init".into() })), says: Arc::default() };
    let plugin = PluginRef { format, id: id.into(), path: "/nowhere".into(), state: None };
    host.insert(uid, Process::Shared, &plugin, Box::new(fake.clone()));
    let mut device = Device::create("EQ", uid).unwrap();
    device.name = "Fake".into();
    device.params = super::device_params(&fake.clone().params());
    device.plugin = Some(plugin);
    (device, fake)
}

struct Silent;

impl PluginProcessor for Silent {
    fn process(&mut self, _ctx: &Context, _notes: &[NoteOn], _params: &[f32], _buf: &mut Block, _key: Option<&Block>) {}
    fn release_all(&mut self) {}
    fn stop(&mut self) {}
}

impl Instance for Fake {
    fn params(&mut self) -> Vec<ParamInfo> {
        vec![ParamInfo { id: 7, name: "Cutoff".into(), min: 0.0, max: 1.0, default: 0.5, value: self.sound.lock().unwrap().cutoff }]
    }
    fn offers(&mut self) -> Vec<Offered> {
        PROGRAMS.iter().enumerate().map(|(i, name)| Offered { name: name.to_string(), group: String::new(), about: String::new(), origin: Origin::Factory(i as i32) }).collect()
    }
    fn load_offered(&mut self, preset: &Origin) -> Result<(), String> {
        let Origin::Factory(number) = preset else { return Err("not one of its presets".into()) };
        let name = PROGRAMS.get(*number as usize).ok_or("no such preset")?;
        *self.sound.lock().unwrap() = Sound { cutoff: (*number + 1) as f64 / 10.0, patch: name.to_string() };
        Ok(())
    }
    fn processor(&mut self, _sample_rate: f32, _param_ids: Vec<u32>, _send_initial: bool) -> Option<Box<dyn PluginProcessor>> {
        Some(Box::new(Silent))
    }
    fn save_state(&mut self) -> Option<Vec<u8>> {
        let sound = self.sound.lock().unwrap();
        Some(state(sound.cutoff, &sound.patch))
    }
    fn load_state(&mut self, data: &[u8]) -> bool {
        let text = String::from_utf8_lossy(data).into_owned();
        let Some((Ok(cutoff), patch)) = text.split_once(' ').map(|(c, p)| (c.parse(), p)) else { return false };
        *self.sound.lock().unwrap() = Sound { cutoff, patch: patch.into() };
        true
    }
    fn has_editor(&mut self) -> bool {
        false
    }
    fn open_editor(&mut self, _desktop: &Desktop, _title: &str) -> Result<Editor, String> {
        Err("no windows in tests".into())
    }
    fn close_editor(&mut self) {}
    fn editor_resized(&mut self, _width: u32, _height: u32) -> Option<(u32, u32)> {
        None
    }
    fn take_resize(&mut self) -> Option<(u32, u32)> {
        None
    }
    fn idle(&mut self, events: &mut Vec<PluginEvent>) -> Option<Duration> {
        events.append(&mut self.says.lock().unwrap());
        None
    }
    fn set_param(&mut self, _id: u32, plain: f64) {
        self.sound.lock().unwrap().cutoff = plain;
    }
}

/// Has the plugin of the device `uid`, loaded or not, be `samples` late.
pub fn late(host: &mut PluginHost, uid: Uid, samples: u32) {
    host.latencies.insert(uid, samples);
}
