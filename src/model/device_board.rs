//! Devices copied from a track's chain and pasted onto a track: each with everything it carries
//! (parameters, plugin state, samples, modulators, its kit or pattern), and the parallel chains on
//! its outputs with it.

use std::collections::{BTreeSet, HashMap};

use super::{fits, AudioSource, Branch, Device, ParamTarget, Project, Track, Uid};

/// Devices copied, in their track's order: those picked, and with each what goes along with it,
/// what stands in for it and the devices in the parallel chains on its outputs. Those are still
/// named by the ids they had; a pasted copy gets ids of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceBoard {
    pub devices: Vec<Device>,
}

impl DeviceBoard {
    /// Whether the device at `i` is one picked, which a paste puts into a chain, rather than one
    /// that goes along with another copied.
    fn picked(&self, i: usize) -> bool {
        let d = &self.devices[i];
        let along = |id: Uid| self.devices.iter().any(|o| o.id == id);
        !d.branch.is_some_and(|b| along(b.source)) && !d.stands_in_for.is_some_and(along)
    }

    /// The devices picked, by name.
    pub fn names(&self) -> Vec<&str> {
        (0..self.devices.len()).filter(|i| self.picked(*i)).map(|i| self.devices[i].name.as_str()).collect()
    }

    /// "Key Filter", or "3 devices".
    pub fn describe(&self) -> String {
        match self.names()[..] {
            [one] => one.to_string(),
            ref many => format!("{} devices", many.len()),
        }
    }
}

impl Track {
    /// Copies the devices of `ids` that are on this track, with what goes along with each.
    pub fn copy_devices(&self, ids: &BTreeSet<Uid>) -> Option<DeviceBoard> {
        let mut taken: BTreeSet<Uid> = self.devices.iter().map(|d| d.id).filter(|id| ids.contains(id)).collect();
        // What goes along with a device taken goes too, and so on: the chains on its outputs, and
        // what stands in for each.
        loop {
            let more: Vec<Uid> = self
                .devices
                .iter()
                .filter(|d| !taken.contains(&d.id))
                .filter(|d| d.branch.is_some_and(|b| taken.contains(&b.source)) || d.stands_in_for.is_some_and(|o| taken.contains(&o)))
                .map(|d| d.id)
                .collect();
            if more.is_empty() {
                break;
            }
            taken.extend(more);
        }
        let devices: Vec<Device> = self.devices.iter().filter(|d| taken.contains(&d.id)).cloned().collect();
        (!devices.is_empty()).then_some(DeviceBoard { devices })
    }

    /// Where a device of `device`'s kind goes when nothing says where: the last place in the
    /// track's own chain that its kind keeps in order (note effects, instruments, audio effects,
    /// video effects). None where the chain doesn't take it, as an instrument on a return.
    fn end_of_kind(&self, device: &Device) -> Option<usize> {
        let kinds: Vec<_> = self.chain(None).iter().map(|i| self.devices[*i].kind).collect();
        let chain = self.chain_kind(None);
        chain.takes(device.kind).then(|| (0..=kinds.len()).rev().find(|at| fits(&kinds, chain, *at, device.kind, None)).unwrap_or(kinds.len()))
    }

    /// The place in its chain right after `device` and what stands in for it.
    fn after(&self, device: Uid) -> Option<(Option<Branch>, usize)> {
        let branch = self.devices.iter().find(|d| d.id == device)?.branch;
        let chain = self.chain(branch);
        let at = chain.iter().position(|i| self.devices[*i].id == device)?;
        let along = chain[at + 1..].iter().take_while(|i| self.devices[**i].stands_in_for == Some(device)).count();
        Some((branch, at + 1 + along))
    }
}

impl Project {
    /// Pastes copies of `board`'s devices onto the track `track`, each with an id of its own, in
    /// their order. A device picked goes right after the device `after`, or after the one put
    /// there before it, where its kind keeps that chain in order (in a parallel chain, only what
    /// the chain takes and no device with chains of its own); else, and with no `after`, at the
    /// end of its kind in the track's own chain. What went along with each comes along. What the
    /// track doesn't take, as a return no instruments, is left out with that.
    /// What a copy took from its track (a sidechain from it, for an Audio modulator too, or a video
    /// input of its picture) and modulator mappings to devices not pasted with it are left off.
    /// Gives the ids of the copies of the devices picked.
    pub fn paste_devices(&mut self, track: Uid, board: &DeviceBoard, after: Option<Uid>) -> Vec<Uid> {
        let Some(on_track) = self.track(track).map(|t| t.devices.iter().map(|d| d.id).collect::<BTreeSet<Uid>>()) else {
            return Vec::new();
        };
        let sends: Vec<Uid> = self.track(track).map_or(Vec::new(), |t| t.sends.iter().map(|s| s.to).collect());
        let fresh: HashMap<Uid, Uid> = board.devices.iter().map(|d| (d.id, self.new_id())).collect();
        let follow = |id: Uid| fresh.get(&id).copied();
        let here = |id: Uid| id == track || on_track.contains(&id) || fresh.contains_key(&id);
        let copies: Vec<(bool, Device)> = board
            .devices
            .iter()
            .enumerate()
            .map(|(i, original)| {
                let picked = board.picked(i);
                let mut d = original.clone();
                d.id = fresh[&original.id];
                d.branch = if picked { None } else { d.branch.and_then(|b| Some(Branch { source: follow(b.source)?, ..b })) };
                d.stands_in_for = if picked { None } else { d.stands_in_for.and_then(follow) };
                // What it hears of a device copied with it, it hears of that one's copy. A key comes
                // from another track, but what is only followed or drawn can be on its own.
                let there = |s: AudioSource| s.following(|id| follow(id).unwrap_or(id));
                d.sidechain = if d.draws_sound() { d.sidechain.map(there) } else { d.sidechain.filter(|s| !here(s.of())) };
                d.modulators.iter_mut().for_each(|m| m.follow.from = m.follow.from.map(there));
                for input in &mut d.inputs {
                    input.source = input.source.filter(|t| *t != track);
                }
                for m in &mut d.modulators {
                    m.targets.retain_mut(|t| match t.target {
                        ParamTarget::Device { device, param } => match follow(device) {
                            Some(device) => {
                                t.target = ParamTarget::Device { device, param };
                                true
                            }
                            None => false,
                        },
                        ParamTarget::Volume | ParamTarget::Pan => true,
                        ParamTarget::Send(to) => sends.contains(&to),
                    });
                }
                (picked, d)
            })
            .collect();
        let Some(t) = self.track_mut(track) else { return Vec::new() };
        // The device the next one picked goes after: `after`, then each put there.
        let mut last = after;
        let mut pasted = Vec::new();
        for (picked, device) in copies {
            if !picked {
                if ![device.stands_in_for, device.branch.map(|b| b.source)].iter().flatten().all(|on| t.devices.iter().any(|d| d.id == *on)) {
                    continue;
                }
                // What stands in for a device follows it; a parallel chain's devices end its chain.
                match device.stands_in_for.and_then(|o| t.after(o)) {
                    Some((branch, at)) => t.insert_in_chain(device, branch, at),
                    None => {
                        let (branch, at) = (device.branch, t.chain(device.branch).len());
                        t.insert_in_chain(device, branch, at);
                    }
                }
                continue;
            }
            let goes = |(branch, at): &(Option<Branch>, usize)| {
                let kinds: Vec<_> = t.chain(*branch).iter().map(|i| t.devices[*i].kind).collect();
                fits(&kinds, t.chain_kind(*branch), *at, device.kind, None) && (branch.is_none() || device.output_capacity() == 0)
            };
            let id = device.id;
            let (branch, at) = match last.and_then(|a| t.after(a)).filter(goes) {
                Some(place) => {
                    last = Some(id);
                    place
                }
                None => match t.end_of_kind(&device) {
                    Some(at) => (None, at),
                    None => continue,
                },
            };
            t.insert_in_chain(device, branch, at);
            pasted.push(id);
        }
        pasted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AudioSource;

    /// A track of a Key Filter, a Polysynth, a Drum Machine with a Reverb on its first pad's output,
    /// and an EQ, with a modulator on the EQ moving the Polysynth and the track's volume.
    fn project() -> (Project, Uid, Uid) {
        let mut p = Project::empty();
        let source = p.add_track("Source");
        let target = p.add_track("Target");
        let ids: Vec<Uid> = (0..5).map(|_| p.new_id()).collect();
        let t = p.track_mut(source).unwrap();
        for (name, id) in ["Key Filter", "Polysynth", "Drum Machine", "EQ"].into_iter().zip(&ids) {
            t.devices.push(Device::create(name, *id).unwrap());
        }
        let mut reverb = Device::create("Reverb", ids[4]).unwrap();
        reverb.branch = Some(Branch { source: ids[2], output: 0 });
        t.devices.push(reverb);
        let mut m = crate::model::Modulator::new(4.0);
        m.targets.push(crate::model::Modulation { target: ParamTarget::Device { device: ids[1], param: 0 }, amount: 0.5 });
        m.targets.push(crate::model::Modulation { target: ParamTarget::Volume, amount: 0.25 });
        t.devices[3].modulators.push(m);
        t.devices[3].sidechain = Some(AudioSource::Track(target));
        t.devices[1].params[0].value = 0.123;
        (p, source, target)
    }

    fn names(p: &Project, track: Uid) -> Vec<(String, Option<Branch>)> {
        p.track(track).unwrap().devices.iter().map(|d| (d.name.clone(), d.branch)).collect()
    }

    fn id_of(p: &Project, track: Uid, name: &str) -> Uid {
        p.track(track).unwrap().devices.iter().find(|d| d.name == name).unwrap().id
    }

    #[test]
    fn a_device_copied_takes_its_parallel_chains_and_pastes_with_ids_of_its_own() {
        let (mut p, source, target) = project();
        let machine = id_of(&p, source, "Drum Machine");
        let board = p.track(source).unwrap().copy_devices(&[machine].into()).unwrap();
        assert_eq!(board.devices.len(), 2, "the Reverb on its output comes along");
        assert_eq!(board.describe(), "Drum Machine");
        let made = p.paste_devices(target, &board, None);
        let t = p.track(target).unwrap();
        assert_eq!(made, vec![t.devices[0].id]);
        assert_ne!(made[0], machine, "a copy has an id of its own");
        assert_eq!(t.devices[1].branch, Some(Branch { source: made[0], output: 0 }), "its chain follows the copy");
        assert_ne!(t.devices[1].id, id_of(&p, source, "Reverb"));
        assert_eq!(p.track(source).unwrap().devices.len(), 5, "the original stays as it was");
    }

    #[test]
    fn devices_paste_in_the_chains_kind_order() {
        let (mut p, source, target) = project();
        let t = p.track_mut(target).unwrap();
        t.devices.push(Device::create("Arpeggiator", Uid(9001)).unwrap());
        t.devices.push(Device::create("Acid Synth", Uid(9002)).unwrap());
        t.devices.push(Device::create("Delay", Uid(9003)).unwrap());
        let picked: BTreeSet<Uid> = ["EQ", "Key Filter", "Polysynth"].iter().map(|n| id_of(&p, source, n)).collect();
        let board = p.track(source).unwrap().copy_devices(&picked).unwrap();
        assert_eq!(board.names(), ["Key Filter", "Polysynth", "EQ"], "in the order of their chain");
        // Without a place, each at the end of its kind.
        p.paste_devices(target, &board, None);
        let order: Vec<String> = names(&p, target).into_iter().map(|n| n.0).collect();
        assert_eq!(order, ["Arpeggiator", "Key Filter", "Acid Synth", "Polysynth", "Delay", "EQ"]);
    }

    #[test]
    fn devices_paste_after_the_device_given_where_their_kind_fits_there() {
        let (mut p, source, target) = project();
        let t = p.track_mut(target).unwrap();
        for (name, id) in [("Arpeggiator", 9001), ("Acid Synth", 9002), ("Delay", 9003), ("Reverb", 9004)] {
            t.devices.push(Device::create(name, Uid(id)).unwrap());
        }
        let eq = id_of(&p, source, "EQ");
        let board = p.track(source).unwrap().copy_devices(&[eq].into()).unwrap();
        p.paste_devices(target, &board, Some(Uid(9003)));
        let order: Vec<String> = names(&p, target).into_iter().map(|n| n.0).collect();
        assert_eq!(order, ["Arpeggiator", "Acid Synth", "Delay", "EQ", "Reverb"], "right after the Delay");
        // Neither a note effect nor an instrument can follow the Delay: each goes to the end of
        // its kind.
        let picked: BTreeSet<Uid> = ["Key Filter", "Polysynth"].iter().map(|n| id_of(&p, source, n)).collect();
        let board = p.track(source).unwrap().copy_devices(&picked).unwrap();
        let made = p.paste_devices(target, &board, Some(Uid(9003)));
        let order: Vec<String> = names(&p, target).into_iter().map(|n| n.0).collect();
        assert_eq!(order, ["Arpeggiator", "Key Filter", "Acid Synth", "Polysynth", "Delay", "EQ", "Reverb"]);
        assert_eq!(made.len(), 2);
    }

    #[test]
    fn into_a_parallel_chain_only_what_it_takes() {
        let (mut p, source, _) = project();
        let reverb = id_of(&p, source, "Reverb");
        let picked: BTreeSet<Uid> = ["EQ", "Polysynth"].iter().map(|n| id_of(&p, source, n)).collect();
        let board = p.track(source).unwrap().copy_devices(&picked).unwrap();
        p.paste_devices(source, &board, Some(reverb));
        let machine = id_of(&p, source, "Drum Machine");
        let chain: Vec<(String, Option<Branch>)> = names(&p, source);
        let pad = Some(Branch { source: machine, output: 0 });
        assert_eq!(chain.iter().filter(|d| d.1 == pad).map(|d| d.0.as_str()).collect::<Vec<_>>(), ["Reverb", "EQ"], "the EQ after the Reverb on the pad");
        assert_eq!(chain.iter().filter(|d| d.0 == "Polysynth" && d.1.is_none()).count(), 2, "an instrument can't go there: the track's own chain takes it");
    }

    #[test]
    fn what_a_copy_took_from_its_track_and_from_devices_left_behind_is_left_off() {
        let (mut p, source, target) = project();
        let eq = id_of(&p, source, "EQ");
        let synth = id_of(&p, source, "Polysynth");
        let board = p.track(source).unwrap().copy_devices(&[eq].into()).unwrap();
        // Onto the track it took its sidechain from: none there.
        let made = p.paste_devices(target, &board, None);
        let copy = &p.track(target).unwrap().devices[0];
        assert_eq!(copy.id, made[0]);
        assert_eq!(copy.sidechain, None, "a sidechain from its own track is none");
        assert_eq!(copy.modulators[0].targets.iter().map(|t| t.target).collect::<Vec<_>>(), [ParamTarget::Volume], "the Polysynth wasn't copied with it");
        // Copied with what it moves, it moves the copy.
        let board = p.track(source).unwrap().copy_devices(&[eq, synth].into()).unwrap();
        let made = p.paste_devices(source, &board, None);
        let t = p.track(source).unwrap();
        let eq_copy = t.devices.iter().find(|d| d.id == made[1]).unwrap();
        assert_eq!(eq_copy.modulators[0].targets[0].target, ParamTarget::Device { device: made[0], param: 0 });
        assert_eq!(eq_copy.sidechain, Some(AudioSource::Track(target)), "from another track, kept");
        assert_eq!(t.devices.iter().find(|d| d.id == made[0]).unwrap().params[0].value, 0.123, "with its parameters");
    }

    #[test]
    fn what_a_copy_follows_is_the_copy_of_what_was_copied_with_it_or_the_same_as_before() {
        let (mut p, source, target) = project();
        let (eq, synth, machine) = (id_of(&p, source, "EQ"), id_of(&p, source, "Polysynth"), id_of(&p, source, "Drum Machine"));
        let kick = |machine: Uid| AudioSource::Output(Branch { source: machine, output: 0 });
        let t = p.track_mut(source).unwrap();
        let follows = t.devices.iter_mut().find(|d| d.id == eq).unwrap();
        for from in [AudioSource::Device(synth), kick(machine)] {
            follows.add_modulator(crate::model::Modulator::audio(Some(from), Vec::new()));
        }
        let board = p.track(source).unwrap().copy_devices(&[eq, machine].into()).unwrap();
        for onto in [source, target] {
            let made = p.paste_devices(onto, &board, None);
            let t = p.track(onto).unwrap();
            let of = |name: &str| t.devices.iter().find(|d| made.contains(&d.id) && d.name == name).unwrap();
            let from: Vec<Option<AudioSource>> = of("EQ").modulators[1..].iter().map(|m| m.follow.from).collect();
            assert_eq!(from, [Some(AudioSource::Device(synth)), Some(kick(of("Drum Machine").id))]);
        }
    }

    #[test]
    fn a_paste_is_one_step_undone_with_the_history() {
        let (mut p, source, target) = project();
        let selection = crate::session::Selection::default();
        let mut history = crate::history::History::start(&p, &selection, "Start");
        let picked: BTreeSet<Uid> = ["Key Filter", "Drum Machine"].iter().map(|n| id_of(&p, source, n)).collect();
        let board = p.track(source).unwrap().copy_devices(&picked).unwrap();
        let before = p.clone();
        p.paste_devices(target, &board, None);
        assert_eq!(p.track(target).unwrap().devices.len(), 3);
        history.commit(&mut p, &selection, false, Some("Paste Devices".into()));
        let mut selection = selection;
        history.undo(&mut p, &mut selection);
        assert_eq!(p.track(target).unwrap().devices.len(), 0);
        assert_eq!(p.tracks, before.tracks);
    }
}
