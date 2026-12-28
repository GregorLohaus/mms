//! What on its own track can key a device: what is ahead of it, and what is beside it on another output
//! of the device its parallel chain is on, so that nothing goes round in a loop. And in which order what
//! is on those outputs plays, as one that keys another has to come before it.

use std::collections::HashMap;

use super::{AudioSource, Branch, Device, Outlet, Project, Track, Uid};

/// One of the things played, one after another, for a device with several outputs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Turn {
    /// A device in the chain on one of them, by its place in the track's devices.
    Device(usize),
    /// An output, once its chain has played.
    Output(usize),
}

impl Track {
    /// The device that is heard where `device` is: what stands in for it, where that is on.
    pub fn played(&self, device: Uid) -> Uid {
        self.stand_in(device).filter(|d| d.on()).map_or(device, |d| d.id)
    }

    fn index_of(&self, device: Uid) -> Option<usize> {
        self.devices.iter().position(|d| d.id == device)
    }

    /// Whether `source` is on this track.
    pub fn has(&self, source: AudioSource) -> bool {
        source.of() == self.id || self.index_of(source.of()).is_some()
    }

    /// What is played last of `source`, where that is in a chain on an output of `split`, or is one.
    fn turn(&self, split: Uid, source: AudioSource) -> Option<Turn> {
        match source {
            AudioSource::Output(b) if b.source == split => Some(Turn::Output(b.output)),
            AudioSource::Device(id) => self.index_of(self.played(id)).filter(|i| self.devices[*i].branch.is_some_and(|b| b.source == split)).map(Turn::Device),
            _ => None,
        }
    }

    /// What has to be played right before `turn` of those on the outputs of `split`: what comes before
    /// it in its chain, and what keys it.
    fn waits_for(&self, split: Uid, turn: Turn) -> impl Iterator<Item = Turn> {
        let (branch, before, key) = match turn {
            Turn::Output(output) => (Some(Branch { source: split, output }), self.devices.len(), None),
            Turn::Device(i) => (self.devices[i].branch, i, self.devices[i].sidechain.filter(|_| !self.devices[i].draws_sound())),
        };
        let chained = self.devices[..before].iter().rposition(|d| d.branch == branch).map(Turn::Device);
        chained.into_iter().chain(key.and_then(|key| self.turn(split, key)))
    }

    /// In which order all on the outputs of the device at `index` is played: as it comes, but for what
    /// keys something, which is played before that.
    pub fn turns(&self, index: usize) -> Vec<Turn> {
        let split = &self.devices[index];
        let count = split.output_capacity();
        let on = |d: &Device| d.branch.is_some_and(|b| b.source == split.id && b.output < count);
        let mut left: Vec<Turn> = (0..self.devices.len()).filter(|i| on(&self.devices[*i])).map(Turn::Device).chain((0..count).map(Turn::Output)).collect();
        let mut turns = Vec::with_capacity(left.len());
        while !left.is_empty() {
            // One is always ready, as no key makes a loop (see `Project::fit_sources`).
            let ready = left.iter().position(|turn| self.waits_for(split.id, *turn).all(|before| !left.contains(&before)));
            turns.push(left.remove(ready.unwrap_or(0)));
        }
        turns
    }

    /// Whether `source`, on this track, has come out by the time `device` plays, so that it can key it.
    pub fn comes_before(&self, source: AudioSource, device: Uid) -> bool {
        let Some(at) = self.index_of(device) else { return false };
        let of = match source {
            AudioSource::Before(id) => return id == self.id,
            AudioSource::Track(_) | AudioSource::Fader(_) => return false,
            AudioSource::Device(id) => id,
            AudioSource::Output(b) => b.source,
        };
        let Some(from) = self.index_of(of) else { return false };
        // Where in the track's own chain they are, or what they are in the chains of.
        let root = |i: usize| self.devices[i].branch.map_or(Some(i), |b| self.index_of(b.source));
        let (Some(own), Some(theirs)) = (root(at), root(from)) else { return false };
        if own != theirs {
            return theirs < own;
        }
        let split = self.devices[own].id;
        let Some(first) = self.turn(split, source).filter(|_| self.devices[at].branch.is_some()) else { return false };
        let (mut next, mut seen) = (vec![first], Vec::new());
        while let Some(turn) = next.pop() {
            if turn == Turn::Device(at) {
                return false;
            }
            if !seen.contains(&turn) {
                seen.push(turn);
                next.extend(self.waits_for(split, turn));
            }
        }
        true
    }

    /// Lets go of the keys that come from this track later than what they key, which has been moved
    /// ahead of them, say.
    pub(super) fn fit_keys(&mut self) {
        for i in 0..self.devices.len() {
            let device = &self.devices[i];
            if !device.draws_sound() && device.sidechain.is_some_and(|key| self.has(key) && !self.comes_before(key, device.id)) {
                self.devices[i].sidechain = None;
            }
        }
    }
}

/// What can key each of a track's devices: what the other tracks give, which is the same for all of
/// them, and what of its own comes before it.
#[derive(Default)]
pub struct KeySources {
    own: HashMap<Uid, Outlet>,
    others: Vec<Outlet>,
}

impl KeySources {
    pub fn of(&self, device: Uid) -> impl Iterator<Item = &Outlet> + Clone {
        self.own.get(&device).into_iter().chain(&self.others)
    }
}

impl Project {
    /// What can key the devices of the track `track` that take a key.
    pub fn key_sources(&self, track: Uid) -> KeySources {
        let Some(t) = self.track(track).filter(|t| t.devices.iter().any(Device::takes_key)) else { return KeySources::default() };
        let mut others = self.outlets();
        let own = self.track_index(track).map(|index| others.remove(index));
        let of = |device: &Device| Some((device.id, own.as_ref()?.only(&|source| t.comes_before(source, device.id))?));
        KeySources { own: t.devices.iter().filter(|d| d.takes_key()).filter_map(of).collect(), others }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::session::Selection;

    /// A track with an EQ, an Audio Layer with a Delay, a Reverb and a Ducker on its first layer and a
    /// Gate and a Saturator on its second, and a Compressor.
    fn song() -> (Project, Uid, HashMap<&'static str, Uid>) {
        let mut p = Project::empty();
        let track = p.add_track("Kick");
        p.add_track("Other");
        let mut ids = HashMap::new();
        for (name, layer) in [("EQ", None), ("Audio Layer", None), ("Delay", Some(0)), ("Reverb", Some(0)), ("Ducker", Some(0)), ("Gate", Some(1)), ("Saturator", Some(1)), ("Compressor", None)] {
            let id = p.new_id();
            let branch = layer.map(|output| Branch { source: ids["Audio Layer"], output });
            p.track_mut(track).unwrap().insert_in_chain(Device::create(name, id).unwrap(), branch, 99);
            ids.insert(name, id);
        }
        (p, track, ids)
    }

    fn picks(outlets: &[Outlet], into: &mut Vec<String>) {
        for o in outlets {
            if o.offered {
                into.push(o.name.clone());
            }
            picks(&o.within, into);
        }
    }

    #[test]
    fn a_device_is_offered_what_is_ahead_of_it_and_beside_it() {
        let (mut p, track, ids) = song();
        let offered = |p: &Project, device: &str| {
            let mut names = Vec::new();
            picks(&p.key_sources(track).of(ids[device]).filter(|o| o.name == "Kick").cloned().collect::<Vec<_>>(), &mut names);
            names.join(", ")
        };
        assert_eq!(offered(&p, "Ducker"), "Before Devices, EQ, Delay, Reverb, Layer 2, Gate, Saturator");
        assert_eq!(offered(&p, "Gate"), "Before Devices, EQ, Layer 1, Delay, Reverb, Ducker");
        assert_eq!(offered(&p, "Compressor"), "Before Devices, EQ, Audio Layer, Layer 1, Delay, Reverb, Ducker, Layer 2, Gate, Saturator");
        assert_eq!(p.key_sources(track).of(ids["Ducker"]).map(|o| o.name.as_str()).collect::<Vec<_>>(), ["Kick", "Other"]);
        // The gate keyed from the first layer, what is after it there would come back round to it.
        p.set_key(ids["Gate"], Some(AudioSource::Device(ids["Ducker"]))).unwrap();
        assert_eq!(offered(&p, "Ducker"), "Before Devices, EQ, Delay, Reverb");
        assert!(p.set_key(ids["Ducker"], Some(AudioSource::Device(ids["Saturator"]))).unwrap_err().contains("loop"));
        // From before the ducker, both can key each other's layer.
        p.set_key(ids["Gate"], Some(AudioSource::Device(ids["Reverb"]))).unwrap();
        p.set_key(ids["Ducker"], Some(AudioSource::Device(ids["Gate"]))).unwrap();
        let t = p.track(track).unwrap();
        let at = |name: &str| Turn::Device(t.index_of(ids[name]).unwrap());
        let turns = t.turns(1);
        let at_turn = |turn: Turn| turns.iter().position(|s| *s == turn).unwrap();
        assert!(at_turn(at("Reverb")) < at_turn(at("Gate")) && at_turn(at("Gate")) < at_turn(at("Ducker")) && at_turn(at("Ducker")) < at_turn(Turn::Output(0)), "{turns:?}");
        assert_eq!(turns.len(), 5 + crate::model::layer::MOST);
        for wrong in [AudioSource::Track(track), AudioSource::Fader(track), AudioSource::Device(ids["Compressor"]), AudioSource::Device(ids["Audio Layer"])] {
            assert!(p.set_key(ids["Ducker"], Some(wrong)).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn moving_or_taking_away_devices_leaves_no_key_that_goes_round() {
        let (mut p, track, ids) = song();
        let layer = |output| Branch { source: ids["Audio Layer"], output };
        p.set_key(ids["Ducker"], Some(AudioSource::Output(layer(1)))).unwrap();
        p.set_key(ids["Compressor"], Some(AudioSource::Device(ids["EQ"]))).unwrap();
        p.fit_routing();
        let selection = Selection::default();
        let mut history = History::start(&p, &selection, "Start");
        let start = p.clone();
        let key = |p: &Project, name: &str| p.track(track).unwrap().devices.iter().find(|d| d.id == ids[name]).and_then(|d| d.sidechain);
        assert!(key(&p, "Ducker").is_some() && key(&p, "Compressor").is_some());
        type Change<'a> = (&'a str, &'a dyn Fn(&mut Track), [bool; 2]);
        let place = |t: &Track, name: &str| t.index_of(ids[name]).unwrap();
        let changes: [Change; 5] = [
            ("the ducker into the layer that keys it", &|t| t.move_to_chain(place(t, "Ducker"), Some(layer(1)), 0), [false, true]),
            ("the ducker after the layers", &|t| t.move_to_chain(place(t, "Ducker"), None, 9), [true, true]),
            ("the compressor to the front", &|t| t.move_to_chain(place(t, "Compressor"), None, 0), [true, false]),
            ("the compressor into the first layer", &|t| t.move_to_chain(place(t, "Compressor"), Some(layer(0)), 0), [true, true]),
            ("the EQ gone", &|t| t.remove_device(ids["EQ"]), [true, false]),
        ];
        for (what, change, stay) in changes {
            let mut p = start.clone();
            change(p.track_mut(track).unwrap());
            p.fit_routing();
            assert_eq!([key(&p, "Ducker").is_some(), key(&p, "Compressor").is_some()], stay, "{what}");
            history.commit(&mut p, &selection, false, None);
            history.undo(&mut p, &mut selection.clone());
            assert!(p == start, "{what}: undone, the key is back");
        }
        // Two people each keyed one by the other's layer: the first lets go.
        p.track_mut(track).unwrap().devices.iter_mut().find(|d| d.id == ids["Gate"]).unwrap().sidechain = Some(AudioSource::Output(layer(0)));
        p.fit_routing();
        assert_eq!((key(&p, "Ducker"), key(&p, "Gate")), (None, Some(AudioSource::Output(layer(0)))));
        // A copy of the track is keyed from the copy.
        let mut p = start.clone();
        let copy = p.duplicate_tracks(&[track])[0];
        p.fit_routing();
        let copy = p.track(copy).unwrap();
        let of = |name: &str| copy.devices.iter().find(|d| d.name == name).unwrap();
        assert_eq!(of("Ducker").sidechain, Some(AudioSource::Output(Branch { source: of("Audio Layer").id, output: 1 })));
        assert_eq!(of("Compressor").sidechain, Some(AudioSource::Device(of("EQ").id)));
    }
}
