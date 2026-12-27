//! The Script's own: what is written in it, and what of that plays (see `crate::script`).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use super::{Device, Param, ParamTarget, Track, Uid};
use crate::script::{Language, Made};

/// What is written in a Script, an Audio Script or an Instrument Script.
#[derive(Clone, PartialEq, Debug)]
pub struct Script {
    pub language: Language,
    /// As it is written now, whatever is wrong in it.
    pub text: Arc<str>,
    /// As it was when nothing was, which is what plays.
    pub plays: Arc<str>,
}

impl Script {
    /// What a device written in `language` is new.
    pub fn new(language: Language) -> Self {
        Self { language, text: language.starter().into(), plays: language.starter().into() }
    }

    /// What came of what plays.
    pub fn said(&self) -> Arc<Made> {
        self.language.make(&self.plays)
    }

    /// A number that is another one for another script that plays.
    pub fn version(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.plays.hash(&mut hasher);
        hasher.finish()
    }

    /// The parameters its knobs are.
    pub fn params(&self) -> Vec<Param> {
        self.said().as_ref().as_ref().map_or(Vec::new(), |said| said.knobs().iter().map(|k| k.param()).collect())
    }

    /// What the slots it has for samples are called.
    pub fn slots(&self) -> Vec<String> {
        self.said().as_ref().as_ref().ok().and_then(|said| said.instrument()).map_or(Vec::new(), |plan| plan.samples.iter().map(|s| s.name.clone()).collect())
    }
}

/// Where each knob (or slot) of `old` is in `new`: by its name, or in its place where as many are left and it
/// is the name that is new, as while that is typed.
fn same_names(old: &[&str], new: &[&str]) -> Vec<Option<usize>> {
    let named = |all: &[&str], name: &str| all.iter().position(|n| *n == name);
    let renamed = |i: usize| old.len() == new.len() && named(old, new[i]).is_none();
    old.iter().enumerate().map(|(i, name)| named(new, name).or_else(|| renamed(i).then_some(i))).collect()
}

impl Device {
    /// Has it be what `script` says: its knobs as they start, and a slot for each of its samples.
    pub fn set_script(&mut self, script: Script) {
        self.params = script.params();
        self.samples.resize(script.slots().len(), None);
        self.script = Some(script);
    }

    /// Puts the recording or video at `path` in the slot `slot` of its script, its root the key the
    /// file says it is of, or C3. Says whether there is that slot.
    pub fn load_script_sample(&mut self, slot: usize, path: std::path::PathBuf) -> bool {
        let Some(said) = self.script.as_ref().map(Script::said) else { return false };
        let Some(of) = said.as_ref().as_ref().ok().and_then(|s| s.instrument()).and_then(|plan| plan.samples.get(slot)) else { return false };
        if let Some(root) = of.root.and_then(|knob| self.params.get_mut(knob)) {
            root.value = super::sampler::Said::of_file(&path).note.map_or(root.default, |note| root.normalize(note as f32));
        }
        let mut media = super::MediaRef::default();
        media.set_path(path);
        self.samples[slot] = Some(media);
        true
    }
}

impl Track {
    /// Writes `text` into the Script `device`. Where nothing is wrong in it, it plays, and its knobs
    /// are the device's: one that was there by its name, or was only given another, stays as it was turned,
    /// with its automation and what modulates it; its samples stay in the slots of their names alike. Says what came of it, or None where that is no Script.
    pub fn write_script(&mut self, device: Uid, text: &str) -> Option<Arc<Made>> {
        let d = self.devices.iter_mut().find(|d| d.id == device)?;
        let script = d.script.as_mut()?;
        if *script.text != *text {
            script.text = text.into();
        }
        let made = script.language.make(&script.text);
        if made.is_err() || script.plays == script.text {
            return Some(made);
        }
        let held = script.slots();
        script.plays = script.text.clone();
        let (mut params, slots) = (script.params(), script.slots());
        let names = |all: &[Param]| all.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        let same = |old: &[String], new: &[String]| same_names(&old.iter().map(String::as_str).collect::<Vec<_>>(), &new.iter().map(String::as_str).collect::<Vec<_>>());
        let mut samples = vec![None; slots.len()];
        for (sample, at) in d.samples.drain(..).zip(same(&held, &slots)) {
            if let Some(at) = at {
                samples[at] = sample;
            }
        }
        d.samples = samples;
        let went = same(&names(&d.params), &names(&params));
        for (old, at) in d.params.iter().zip(&went) {
            if let Some(p) = at.map(|at| &mut params[at]) {
                p.value = p.normalize(old.denormalize(old.value));
            }
        }
        d.params = params;
        self.follow_params(device, |param| went.get(param).copied().flatten());
        Some(made)
    }

    /// Does what may give `device` other parameters: automation and modulators go on moving those
    /// they did, by their names, and go where one is gone.
    pub fn with_params_by_name<R>(&mut self, device: Uid, act: impl FnOnce(&mut Device) -> R) -> Option<R> {
        let d = self.devices.iter_mut().find(|d| d.id == device)?;
        // Those of any but a script are what they are.
        let before: Vec<String> = d.script.iter().flat_map(|_| &d.params).map(|p| p.name.clone()).collect();
        let done = act(d);
        let went: Vec<Option<usize>> = before.iter().map(|name| d.params.iter().position(|p| p.name == *name)).collect();
        if !went.iter().enumerate().all(|(i, at)| *at == Some(i)) {
            self.follow_params(device, |param| went.get(param).copied().flatten());
        }
        Some(done)
    }

    /// Has automation and modulators follow the parameters of `device` to where `to` says each went;
    /// what moved one that is gone goes.
    pub fn follow_params(&mut self, device: Uid, to: impl Fn(usize) -> Option<usize>) {
        let follow = |target: &mut ParamTarget| match *target {
            ParamTarget::Device { device: of, param } if of == device => match to(param) {
                Some(param) => {
                    *target = ParamTarget::Device { device, param };
                    true
                }
                None => false,
            },
            _ => true,
        };
        self.automation.retain_mut(|lane| follow(&mut lane.target));
        for m in self.devices.iter_mut().flat_map(|d| &mut d.modulators) {
            m.targets.retain_mut(|t| follow(&mut t.target));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Modulation, Modulator};
    use super::*;

    const SCRIPT: Uid = Uid(7);

    fn target(param: usize) -> ParamTarget {
        ParamTarget::Device { device: SCRIPT, param }
    }

    #[test]
    fn samples_stay_in_their_slots() {
        let mut track = Track::new(Uid(1), "Keys", eframe::egui::Color32::WHITE);
        track.devices.push(Device::create("Instrument Script", SCRIPT).unwrap());
        let written = |names: &[&str]| {
            let slots: String = names.iter().map(|n| format!("local {n} = sample('{n}')\n")).collect();
            let plays: Vec<_> = names.iter().map(|n| format!("{n}:play {{ pitch = note.pitch }}")).collect();
            format!("{slots}return instrument {{ voice = function(note) return mix {{ {} }} end }}", plays.join(", "))
        };
        let files = |track: &Track| track.devices[0].samples.iter().map(|m| m.as_ref().and_then(|m| Some(m.path.as_ref()?.to_string_lossy().into_owned()))).collect::<Vec<_>>();
        let roots = |track: &Track| track.devices[0].params.iter().map(|p| (p.name.clone(), p.format(p.value))).collect::<Vec<_>>();
        assert!(track.write_script(SCRIPT, &written(&["a", "b"])).unwrap().is_ok());
        assert_eq!(files(&track), [None, None]);
        assert!(track.devices[0].load_script_sample(0, "/x/Bell F#2.wav".into()) && track.devices[0].load_script_sample(1, "/x/hit.wav".into()));
        assert_eq!(roots(&track), [("a Root".into(), "F#2".into()), ("b Root".into(), "C3".to_string())]);
        let [bell, hit] = ["/x/Bell F#2.wav", "/x/hit.wav"].map(|p| Some(p.to_string()));
        assert!(track.write_script(SCRIPT, &written(&["b", "c", "a"])).unwrap().is_ok());
        assert_eq!(files(&track), [hit.clone(), None, bell.clone()]);
        assert_eq!(roots(&track)[2], ("a Root".into(), "F#2".to_string()));
        assert!(track.write_script(SCRIPT, &written(&["b", "c", "bell"])).unwrap().is_ok(), "another name for it");
        assert_eq!(files(&track), [hit, None, bell]);
        assert!(track.write_script(SCRIPT, "return 3").unwrap().is_err());
        assert_eq!(files(&track).iter().flatten().count(), 2, "what is wrong changes nothing");
    }

    #[test]
    fn knobs_keep_what_they_are_turned_to_and_what_moves_them() {
        let mut track = Track::new(Uid(1), "Keys", eframe::egui::Color32::WHITE);
        track.devices.push(Device::create("Script", SCRIPT).unwrap());
        let knob = |name: &str, max: u32| format!("local {name} = knob('{name}', {{ max = {max}, default = 0 }})\n");
        let written = |knobs: &[(&str, u32)]| knobs.iter().map(|(n, m)| knob(n, *m)).collect::<String>() + "return input";
        assert!(track.write_script(SCRIPT, &written(&[("a", 1), ("b", 1)])).unwrap().is_ok());
        track.devices[0].params[1].value = 0.5;
        track.ensure_lane(target(0));
        track.ensure_lane(target(1));
        track.devices[0].add_modulator(Modulator::audio(None, vec![Modulation { target: target(1), amount: 0.5 }]));
        // Something wrong in it changes nothing but the text.
        let before = track.clone();
        assert!(track.write_script(SCRIPT, "return inp").unwrap().is_err());
        assert_eq!((&track.devices[0].params, &track.automation), (&before.devices[0].params, &before.automation));
        assert_eq!(&*track.devices[0].script.as_ref().unwrap().text, "return inp");
        assert!(track.write_script(SCRIPT, &written(&[("c", 1), ("d", 1), ("b", 2)])).unwrap().is_ok());
        let d = &track.devices[0];
        assert_eq!(d.params.iter().map(|p| (p.name.as_str(), p.value)).collect::<Vec<_>>(), [("c", 0.0), ("d", 0.0), ("b", 0.25)]);
        assert_eq!(track.automation.iter().map(|l| l.target).collect::<Vec<_>>(), [target(2)]);
        assert_eq!(d.modulators[0].targets[0].target, target(2));
        // Another name is no other knob.
        assert!(track.write_script(SCRIPT, &written(&[("c", 1), ("d", 1), ("bass", 2)])).unwrap().is_ok());
        assert_eq!((track.devices[0].params[2].value, track.automation.len()), (0.25, 1));
        // A preset's knobs are its own, but for those with the same name.
        track.with_params_by_name(SCRIPT, |d| d.params.swap(1, 2));
        assert_eq!(track.automation[0].target, target(1));
        track.with_params_by_name(SCRIPT, |d| d.params.truncate(1));
        assert_eq!((track.automation.len(), track.devices[0].modulators[0].targets.len()), (0, 0));
    }
}
