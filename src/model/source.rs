//! Where sound is taken from within the project: what a track plays, or what comes out of any one of
//! its devices, in whichever chain that is. A track can have it for its input, and a device be keyed
//! by it. It is listened in on, so it goes on where it went before as well. It goes by ids, so it is
//! the same one wherever its track or device is moved and whatever they are called.

use std::collections::HashMap;

use super::{Branch, Device, DeviceKind, Edge, Flow, Graph, Project, Track, TrackInput, Uid};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AudioSource {
    /// What goes into a track's devices: its clips and the input it lets through, or what is played
    /// into a group or a return.
    Before(Uid),
    /// What a track plays (a group all that is in it, a return what is sent to it), as it comes out
    /// of its devices: before its volume, pan and mute.
    Track(Uid),
    /// The same after them.
    Fader(Uid),
    /// What comes out of a device. An instrument's is its own sound, without what the track plays
    /// beside it; an effect's, what it makes of all that comes into it.
    Device(Uid),
    /// An output of a device with several (a pad, a band, a layer), after the chain on it and its
    /// level and pan: before its mute, and whichever is soloed.
    Output(Branch),
}

impl AudioSource {
    /// In the file and as agents say it: `before:<id>`, `track:<id>`, `fader:<id>`, `device:<id>`, or
    /// `output:<id>:<output from 1>`.
    pub fn key(self) -> String {
        match self {
            AudioSource::Before(t) => format!("before:{}", t.0),
            AudioSource::Track(t) => format!("track:{}", t.0),
            AudioSource::Fader(t) => format!("fader:{}", t.0),
            AudioSource::Device(d) => format!("device:{}", d.0),
            AudioSource::Output(b) => format!("output:{}:{}", b.source.0, b.output + 1),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let (kind, rest) = key.split_once(':')?;
        let id = |text: &str| text.parse().ok().map(Uid);
        match kind {
            "before" => id(rest).map(AudioSource::Before),
            "track" => id(rest).map(AudioSource::Track),
            "fader" => id(rest).map(AudioSource::Fader),
            "device" => id(rest).map(AudioSource::Device),
            "output" => {
                let (device, output) = rest.split_once(':')?;
                Some(AudioSource::Output(Branch { source: id(device)?, output: output.parse::<usize>().ok()?.checked_sub(1)? }))
            }
            _ => None,
        }
    }

    /// The track or device it is of.
    pub fn of(self) -> Uid {
        match self {
            AudioSource::Before(id) | AudioSource::Track(id) | AudioSource::Fader(id) | AudioSource::Device(id) => id,
            AudioSource::Output(b) => b.source,
        }
    }

    /// The same one of another track or device: of the copy of what it is of, where that was copied.
    pub fn following(self, follow: impl Fn(Uid) -> Uid) -> Self {
        match self {
            AudioSource::Before(id) => AudioSource::Before(follow(id)),
            AudioSource::Track(id) => AudioSource::Track(follow(id)),
            AudioSource::Fader(id) => AudioSource::Fader(follow(id)),
            AudioSource::Device(id) => AudioSource::Device(follow(id)),
            AudioSource::Output(b) => AudioSource::Output(Branch { source: follow(b.source), ..b }),
        }
    }
}

/// Something to take sound from, by its name among those beside it, and what is further in: a
/// track's devices, a device's outputs, the devices in the chain on one.
#[derive(Clone, PartialEq, Debug)]
pub struct Outlet {
    pub name: String,
    pub source: AudioSource,
    pub within: Vec<Outlet>,
    /// Whether it can be picked, and not only what is further in.
    pub offered: bool,
}

/// What a track's sound before its devices and after its fader are called among what is in it.
const BEFORE_DEVICES: &str = "Before Devices";
const AFTER_FADER: &str = "After Fader";

impl Outlet {
    fn of(track: &Track, name: String) -> Self {
        let end = |name: &str, source| Outlet { name: name.into(), source, within: Vec::new(), offered: true };
        let mut within = vec![end(BEFORE_DEVICES, AudioSource::Before(track.id)), end(AFTER_FADER, AudioSource::Fader(track.id))];
        within.extend(Self::chain(track, None));
        tell_apart(&mut within);
        Outlet { name, source: AudioSource::Track(track.id), within, offered: true }
    }

    fn chain(track: &Track, branch: Option<Branch>) -> Vec<Outlet> {
        let sounding = |i: &usize| track.devices[*i].sounds() && track.devices[*i].stands_in_for.is_none();
        let mut chain: Vec<Outlet> = track.chain(branch).into_iter().filter(sounding).map(|i| Self::device(track, i)).collect();
        tell_apart(&mut chain);
        chain
    }

    fn device(track: &Track, index: usize) -> Self {
        let device = &track.devices[index];
        let mut within: Vec<Outlet> = track
            .listed_outputs(index)
            .into_iter()
            .map(|(output, ..)| {
                let branch = Branch { source: device.id, output };
                // Not by what plays in it, as a layer is listed: that is what comes next here.
                Outlet { name: device.output_name(output), source: AudioSource::Output(branch), within: Self::chain(track, Some(branch)), offered: true }
            })
            .collect();
        tell_apart(&mut within);
        Outlet { name: device.name.clone(), source: AudioSource::Device(device.id), within, offered: true }
    }

    /// The names from it to `source`, its own first; empty where it isn't there.
    pub fn names_to(&self, source: AudioSource) -> Vec<String> {
        if self.source == source {
            return vec![self.name.clone()];
        }
        self.within
            .iter()
            .map(|o| o.names_to(source))
            .find(|names| !names.is_empty())
            .map_or(Vec::new(), |names| std::iter::once(self.name.clone()).chain(names).collect())
    }

    /// It with only what `fits` further in, itself to be picked where that does; None where nothing of
    /// it does.
    pub fn only(&self, fits: &dyn Fn(AudioSource) -> bool) -> Option<Self> {
        let within: Vec<Outlet> = self.within.iter().filter_map(|o| o.only(fits)).collect();
        let offered = fits(self.source);
        (offered || !within.is_empty()).then(|| Outlet { name: self.name.clone(), source: self.source, within, offered })
    }

    pub fn holds(&self, source: AudioSource) -> bool {
        self.source == source || self.within.iter().any(|o| o.holds(source))
    }
}

/// Numbers those that are called the same, so each has a name of its own.
fn tell_apart(outlets: &mut [Outlet]) {
    for i in 1..outlets.len() {
        let name = &outlets[i].name;
        if outlets[..i].iter().any(|o| o.name == *name) {
            let free = (2..).map(|n| format!("{name} {n}")).find(|n| outlets.iter().all(|o| o.name != *n));
            outlets[i].name = free.unwrap_or_default();
        }
    }
}

impl Device {
    /// Whether sound comes out of it.
    pub fn sounds(&self) -> bool {
        matches!(self.kind, DeviceKind::Instrument | DeviceKind::AudioFx)
    }
}

impl Project {
    /// Where among the tracks the one is that `source` is on, while there is such a one. The master
    /// is none: all goes into it.
    pub fn source_track(&self, source: AudioSource) -> Option<usize> {
        let with = |id: Uid, there: &dyn Fn(&Device) -> bool| self.tracks.iter().position(|t| t.devices.iter().any(|d| d.id == id && there(d)));
        match source {
            AudioSource::Before(id) | AudioSource::Track(id) | AudioSource::Fader(id) => self.track_index(id),
            AudioSource::Device(id) => with(id, &Device::sounds),
            AudioSource::Output(b) => with(b.source, &|d| b.output < d.output_capacity()),
        }
    }

    /// All there is to take sound from, each track with what is in it.
    pub fn outlets(&self) -> Vec<Outlet> {
        let mut all: Vec<Outlet> = self.tracks.iter().map(|t| Outlet::of(t, t.name.clone())).collect();
        tell_apart(&mut all);
        all
    }

    /// What the track at `index` can have for its input: all but what its own sound gets to.
    pub fn input_sources(&self, index: usize) -> Vec<Outlet> {
        let back = self.fed_by(index);
        self.outlets().into_iter().zip(back).filter(|(_, back)| !back).map(|(o, _)| o).collect()
    }

    /// The names leading to `source`, its track's first; empty where it is gone.
    pub fn source_names(&self, source: AudioSource) -> Vec<String> {
        let Some(index) = self.source_track(source) else { return Vec::new() };
        let track = &self.tracks[index];
        let name = if self.tracks[..index].iter().any(|t| t.name == track.name) { self.outlets().swap_remove(index).name } else { track.name.clone() };
        Outlet::of(track, name).names_to(source)
    }

    /// Has the track at `index` take its sound from `input`, or says why it can't.
    pub fn set_input(&mut self, index: usize, input: TrackInput) -> Result<(), String> {
        let track = self.tracks.get(index).ok_or("no such track")?;
        if !track.takes_clips() {
            return Err(track.no_clips().into());
        }
        if let TrackInput::Source(source) = input {
            let from = self.source_track(source).ok_or("what it would take its sound from isn't in the project")?;
            if from == index {
                return Err(format!("{} can't take its own sound: that would go round in a loop", track.name));
            }
            if self.fed_by(index)[from] {
                return Err(format!("{} already goes into {}: to take that back would send it round in a loop", track.name, self.tracks[from].name));
            }
        }
        self.tracks[index].input = input;
        Ok(())
    }

    /// Has the device `device` be keyed by `key`, or a Visualizer draw it, or says why it can't.
    pub fn set_key(&mut self, device: Uid, key: Option<AudioSource>) -> Result<(), String> {
        if let Some(source) = key {
            let track = &self.tracks[self.source_track(source).ok_or("what would key it isn't in the project")?];
            let own = track.devices.iter().find(|d| d.id == device && !d.draws_sound() && d.takes_key());
            if let Some(device) = own.filter(|d| !track.comes_before(source, d.id)) {
                return Err(format!("{} plays before that comes out: keyed by it, it would go round in a loop", device.name));
            }
        }
        let device = self.tracks.iter_mut().chain(std::iter::once(&mut self.master)).flat_map(|t| &mut t.devices).find(|d| d.id == device).ok_or("no such device")?;
        if key.is_some() && !device.takes_key() && !device.draws_sound() {
            return Err(format!("{} takes no key", device.name));
        }
        device.sidechain = key;
        Ok(())
    }

    /// The tracks the sound of the one at `index` gets to, itself among them, whatever it would have
    /// for its input.
    fn fed_by(&self, index: usize) -> Vec<bool> {
        let mut graph = self.graph();
        // As inputs go whether they are heard or not, so none makes a loop once it is.
        graph.edges.retain(|e| e.firm || e.flow == Flow::Input);
        graph.edges.iter_mut().for_each(|e| e.firm = e.flow != Flow::Input || e.to != index);
        graph.reached(index)
    }

    /// Lets go of what is taken from something gone, and of the inputs whose track's sound would come
    /// back to it (it has been put in a group it took the sound of, say): the rest go into `graph`. And
    /// of the keys that come from the device's own track after it.
    pub(super) fn fit_sources(&mut self, graph: &mut Graph) {
        for i in 0..self.tracks.len() {
            let TrackInput::Source(source) = self.tracks[i].input else { continue };
            let from = self.source_track(source).filter(|_| self.tracks[i].takes_clips());
            if !from.is_some_and(|from| graph.join(Edge::new(from, i, Flow::Input))) {
                self.tracks[i].input = TrackInput::None;
            }
        }
        let taken = self.tracks.iter().chain(std::iter::once(&self.master)).flat_map(|t| &t.devices).flat_map(Device::listens_to);
        let gone: Vec<AudioSource> = taken.filter(|source| self.source_track(*source).is_none()).collect();
        if !gone.is_empty() {
            let devices = self.tracks.iter_mut().chain(std::iter::once(&mut self.master)).flat_map(|t| &mut t.devices);
            devices.flat_map(Device::listens_to_mut).filter(|from| from.is_some_and(|s| gone.contains(&s))).for_each(|from| *from = None);
        }
        self.tracks.iter_mut().for_each(Track::fit_keys);
    }

    /// Has what stands in for `device` take its place everywhere, for what takes its sound too.
    pub fn keep_stand_in(&mut self, device: Uid) {
        let Some(track) = self.tracks.iter_mut().chain(std::iter::once(&mut self.master)).find(|t| t.devices.iter().any(|d| d.id == device)) else { return };
        let Some(kept) = track.stand_in(device).map(|d| d.id) else { return };
        track.keep_stand_in(device);
        self.sources_follow(&HashMap::from([(device, kept)]));
    }

    /// Puts `device` in the place of the one at `old` (see `Track::replace_device`), for what takes
    /// its sound too.
    pub fn replace_device(&mut self, old: Uid, device: Device) -> Result<(), String> {
        let new = device.id;
        let track = self.tracks.iter_mut().chain(std::iter::once(&mut self.master)).find(|t| t.devices.iter().any(|d| d.id == old)).ok_or("no such device")?;
        track.replace_device(old, device)?;
        self.sources_follow(&HashMap::from([(old, new)]));
        Ok(())
    }

    fn sources_follow(&mut self, now: &HashMap<Uid, Uid>) {
        let follow = |id: Uid| now.get(&id).copied().unwrap_or(id);
        for track in self.tracks.iter_mut().chain(std::iter::once(&mut self.master)) {
            track.sources_follow(follow);
        }
    }
}

impl Track {
    /// Has its input and what its devices listen to be of what `follow` says takes the place of what
    /// they were of.
    pub(super) fn sources_follow(&mut self, follow: impl Fn(Uid) -> Uid) {
        if let TrackInput::Source(source) = &mut self.input {
            *source = source.following(&follow);
        }
        for source in self.devices.iter_mut().flat_map(Device::listens_to_mut).flatten() {
            *source = source.following(&follow);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::model::{Modulator, Monitor, Param};
    use crate::session::Selection;

    /// Drums with a Drum Machine that has a Reverb and an EQ on its first pad, then an Audio Layer
    /// with a Delay on its second layer; a synth, a voice, a return.
    struct Song {
        p: Project,
        drums: Uid,
        synth: Uid,
        voice: Uid,
        back: Uid,
        machine: Uid,
        reverb: Uid,
        eq: Uid,
        layer: Uid,
        delay: Uid,
    }

    fn song() -> Song {
        let mut p = Project::empty();
        let (drums, synth, voice) = (p.add_track("Drums"), p.add_track("Synth"), p.add_track("Voice"));
        let back = p.add_return(Some("Hall".into()));
        let mut add = |track: Uid, name: &str, branch: Option<Branch>| {
            let id = p.new_id();
            let device = Device::create(name, id).unwrap();
            p.track_mut(track).unwrap().insert_in_chain(device, branch, 99);
            id
        };
        let machine = add(drums, "Drum Machine", None);
        let kick = Some(Branch { source: machine, output: 0 });
        let (reverb, eq) = (add(drums, "Reverb", kick), add(drums, "EQ", kick));
        let layer = add(drums, "Audio Layer", None);
        let delay = add(drums, "Delay", Some(Branch { source: layer, output: 1 }));
        add(synth, "Key Filter", None);
        add(synth, "Polysynth", None);
        add(voice, "Compressor", None);
        Song { p, drums, synth, voice, back, machine, reverb, eq, layer, delay }
    }

    impl Song {
        fn at(&self, track: Uid) -> usize {
            self.p.track_index(track).unwrap()
        }

        fn take(&mut self, track: Uid, source: AudioSource) -> Result<(), String> {
            let index = self.at(track);
            self.p.set_input(index, TrackInput::Source(source))
        }

        fn input(&self, track: Uid) -> TrackInput {
            self.p.track(track).unwrap().input
        }

        /// The tracks offered for the input of `track`.
        fn offered(&self, track: Uid) -> Vec<String> {
            self.p.input_sources(self.at(track)).into_iter().map(|o| o.name).collect()
        }
    }

    #[test]
    fn sources_are_read_back_from_what_they_are_saved_as() {
        let branch = Branch { source: Uid(12), output: 2 };
        for (source, key) in [(AudioSource::Before(Uid(5)), "before:5"), (AudioSource::Track(Uid(5)), "track:5"), (AudioSource::Fader(Uid(5)), "fader:5"), (AudioSource::Device(Uid(12)), "device:12"), (AudioSource::Output(branch), "output:12:3")] {
            assert_eq!((source.key().as_str(), AudioSource::from_key(key)), (key, Some(source)));
            assert_eq!(TrackInput::from_key(key), Some(TrackInput::Source(source)));
        }
        for wrong in ["5", "track:", "output:12", "output:12:0", "pad:1", "1+2", "device:x"] {
            assert_eq!(AudioSource::from_key(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn every_device_at_every_depth_is_there_by_the_names_leading_to_it() {
        let s = song();
        let kick = Branch { source: s.machine, output: 0 };
        let all = [
            (vec!["Drums"], AudioSource::Track(s.drums)),
            (vec!["Drums", "Before Devices"], AudioSource::Before(s.drums)),
            (vec!["Drums", "After Fader"], AudioSource::Fader(s.drums)),
            (vec!["Drums", "Drum Machine"], AudioSource::Device(s.machine)),
            (vec!["Drums", "Drum Machine", "Kick"], AudioSource::Output(kick)),
            (vec!["Drums", "Drum Machine", "Kick", "Reverb"], AudioSource::Device(s.reverb)),
            (vec!["Drums", "Drum Machine", "Kick", "EQ"], AudioSource::Device(s.eq)),
            (vec!["Drums", "Audio Layer"], AudioSource::Device(s.layer)),
            (vec!["Drums", "Audio Layer", "Layer 2"], AudioSource::Output(Branch { source: s.layer, output: 1 })),
            (vec!["Drums", "Audio Layer", "Layer 2", "Delay"], AudioSource::Device(s.delay)),
            (vec!["Hall"], AudioSource::Track(s.back)),
        ];
        for (names, source) in all {
            assert_eq!(s.p.source_names(source), names);
            assert_eq!(AudioSource::from_key(&source.key()), Some(source));
        }
        // What makes no sound of its own is none: a note effect.
        let synth = &s.p.outlets()[1];
        assert_eq!(synth.within.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(), ["Before Devices", "After Fader", "Polysynth"]);
    }

    #[test]
    fn those_called_the_same_are_told_apart() {
        let mut s = song();
        s.p.track_mut(s.voice).unwrap().name = "Drums".into();
        s.p.track_mut(s.synth).unwrap().name = "Drums 2".into();
        for _ in 0..2 {
            let id = s.p.new_id();
            let device = Device::create("Compressor", id).unwrap();
            s.p.track_mut(s.voice).unwrap().insert_device(device);
        }
        let last = s.p.track(s.voice).unwrap().devices[2].id;
        assert_eq!(s.p.source_names(AudioSource::Device(last)), ["Drums 3", "Compressor 3"]);
    }

    #[test]
    fn what_would_come_back_round_is_neither_offered_nor_taken() {
        let mut s = song();
        let (drums, synth, voice, back) = (s.drums, s.synth, s.voice, s.back);
        assert_eq!(s.offered(voice), ["Drums", "Synth", "Hall"], "not itself");
        assert!(s.take(voice, AudioSource::Track(voice)).unwrap_err().contains("its own sound"));
        // Along inputs from one to the next, however they are heard.
        s.take(voice, AudioSource::Device(s.reverb)).unwrap();
        s.take(synth, AudioSource::Fader(voice)).unwrap();
        s.p.track_mut(voice).unwrap().monitor = Monitor::Off;
        assert_eq!(s.offered(drums), ["Hall"]);
        let refused = s.take(drums, AudioSource::Device(s.p.track(synth).unwrap().devices[1].id)).unwrap_err();
        assert!(refused.contains("Drums already goes into Synth") && refused.contains("loop"), "{refused}");
        assert_eq!(s.input(drums), TrackInput::None);
        // One's own input is given up for the new one, so it is in no one's way.
        assert_eq!(s.offered(voice), ["Drums", "Hall"], "the synth takes the voice");
        s.take(voice, AudioSource::Track(drums)).unwrap();
        // The group it is in, and a return it sends to.
        let group = s.p.group_tracks(&[drums]).unwrap();
        assert_eq!(s.offered(drums), ["Hall"]);
        assert!(s.take(drums, AudioSource::Fader(group)).is_err());
        assert_eq!(s.offered(voice), ["Group 1", "Drums", "Hall"], "a group is a source for the others");
        let hall = s.p.track_mut(group).unwrap().send_mut(back).unwrap();
        hall.amount.value = 0.5;
        assert!(s.offered(drums).is_empty() && s.take(drums, AudioSource::Track(back)).is_err());
        // Taking what a return plays, a track sends nothing there: neither does what goes into it.
        s.take(synth, AudioSource::Track(back)).unwrap();
        s.p.fit_routing();
        let sends = |s: &Song, t: Uid| s.p.track(t).unwrap().sends.len();
        assert_eq!((sends(&s, synth), sends(&s, voice), sends(&s, group)), (0, 1, 1));
        // A group takes no input, nor does a return.
        assert!(s.take(group, AudioSource::Track(voice)).is_err() && s.take(back, AudioSource::Track(voice)).is_err());
    }

    #[test]
    fn a_source_stays_the_same_one_wherever_it_goes_and_a_copy_takes_from_the_copy() {
        let mut s = song();
        let (drums, voice) = (s.drums, s.voice);
        let source = AudioSource::Device(s.reverb);
        s.take(voice, source).unwrap();
        // Moved to another pad, its track renamed, put in a group and elsewhere in the list.
        let track = s.p.track_mut(drums).unwrap();
        let from = track.devices.iter().position(|d| d.id == s.reverb).unwrap();
        track.move_to_chain(from, Some(Branch { source: s.machine, output: 2 }), 0);
        track.name = "Beat".into();
        s.p.group_tracks(&[drums]).unwrap();
        s.p.shift_track(voice, true);
        s.p.fit_routing();
        assert_eq!(s.input(voice), TrackInput::Source(source));
        assert_eq!(s.p.source_names(source).join(" "), "Beat Drum Machine Snare Reverb");
        // The voice alone copied, it takes from the same; the drums alone, nothing takes from them.
        let copy = s.p.duplicate_tracks(&[voice])[0];
        assert_eq!(s.input(copy), TrackInput::Source(source));
        s.p.duplicate_tracks(&[drums]);
        assert_eq!(s.input(voice), TrackInput::Source(source));
        // Both together, in a group: the copy of the one from the copy of the other.
        let comp = &mut s.p.track_mut(voice).unwrap().devices[0];
        comp.sidechain = Some(AudioSource::Output(Branch { source: s.machine, output: 2 }));
        comp.add_modulator(Modulator::audio(Some(AudioSource::Device(s.reverb)), Vec::new()));
        let both = s.p.group_tracks(&[drums, voice]).unwrap();
        let copied = s.p.duplicate_tracks(&[both])[0];
        let inside: Vec<&Track> = s.p.tracks.iter().filter(|t| t.parent == Some(copied)).collect();
        let (beat, sung) = (inside.iter().find(|t| t.name == "Beat").unwrap(), inside.iter().find(|t| t.name == "Voice").unwrap());
        let of = |name: &str| beat.devices.iter().find(|d| d.name == name).unwrap().id;
        assert_eq!(sung.input, TrackInput::Source(AudioSource::Device(of("Reverb"))));
        assert_eq!(sung.devices[0].sidechain, Some(AudioSource::Output(Branch { source: of("Drum Machine"), output: 2 })));
        assert_eq!(sung.devices[0].modulators[0].follow.from, Some(AudioSource::Device(of("Reverb"))), "what moves with it too");
        assert!(of("Reverb") != s.reverb && s.input(voice) == TrackInput::Source(source));
    }

    #[test]
    fn what_is_taken_from_something_gone_is_let_go_of_and_comes_back_with_it() {
        let mut s = song();
        let (drums, synth, voice) = (s.drums, s.synth, s.voice);
        s.take(voice, AudioSource::Output(Branch { source: s.layer, output: 1 })).unwrap();
        s.take(synth, AudioSource::Device(s.delay)).unwrap();
        let comp = s.p.track(voice).unwrap().devices[0].id;
        s.p.set_key(comp, Some(AudioSource::Device(s.eq))).unwrap();
        assert!(s.p.set_key(comp, Some(AudioSource::Fader(voice))).is_err(), "no device is keyed by what comes after it");
        assert!(s.p.set_key(s.eq, Some(AudioSource::Track(voice))).is_err(), "nor one that takes no key");
        let (id, picture) = (s.p.new_id(), s.p.add_track("Picture"));
        s.p.track_mut(picture).unwrap().devices.push(Device::create("Visualizer", id).unwrap());
        assert!(s.p.set_key(id, Some(AudioSource::Fader(picture))).is_ok(), "but one can draw its own track's");
        s.p.set_key(id, Some(AudioSource::Device(s.eq))).unwrap();
        s.p.track_mut(voice).unwrap().devices[0].add_modulator(Modulator::audio(Some(AudioSource::Device(s.eq)), Vec::new()));
        s.p.fit_routing();
        let mut selection = Selection::default();
        let mut history = History::start(&s.p, &selection, "Start");
        let start = s.p.clone();
        // What keys it, what moves it and what is drawn, each of the same.
        let keyed = |p: &Project| {
            let comp = &p.track(voice).unwrap().devices[0];
            assert_eq!((comp.modulators[0].follow.from, p.track(picture).unwrap().devices[0].sidechain), (comp.sidechain, comp.sidechain));
            comp.sidechain
        };
        // The device with its chains, the pad's effect, the track with all of it.
        for (what, device, stays) in [("the layer", Some(s.layer), [false, false, true]), ("the EQ", Some(s.eq), [true, true, false]), ("the drums", None, [false; 3])] {
            let mut p = start.clone();
            match device {
                Some(id) => p.track_mut(drums).unwrap().remove_device(id),
                None => p.remove_track(drums),
            }
            p.fit_routing();
            let there = |t: Uid| p.track(t).unwrap().input != TrackInput::None;
            assert_eq!([there(voice), there(synth), keyed(&p).is_some()], stays, "{what}");
            let steps = history.entries().len();
            history.commit(&mut p, &selection, false, None);
            assert_eq!(history.entries().len(), steps + 1, "{what}: one step");
            history.undo(&mut p, &mut selection);
            assert!(p == start, "{what}: undone, all of it is back");
        }
        let mut p = start.clone();
        let index = p.track_index(voice).unwrap();
        p.set_input(index, TrackInput::Source(AudioSource::Track(drums))).unwrap();
        history.commit(&mut p, &selection, false, None);
        assert_eq!(history.entries().last().unwrap().label, "Track Input");
    }

    #[test]
    fn put_in_what_it_takes_from_a_track_lets_go_of_it() {
        let mut s = song();
        let (drums, voice) = (s.drums, s.voice);
        let group = s.p.group_tracks(&[drums]).unwrap();
        s.take(voice, AudioSource::Track(group)).unwrap();
        assert!(s.p.move_into(voice, Some(group)));
        s.p.fit_routing();
        assert_eq!(s.input(voice), TrackInput::None);
        // Two who have each taken the other's at the same time: the first in the list has it.
        s.p.move_into(voice, None);
        s.p.track_mut(drums).unwrap().input = TrackInput::Source(AudioSource::Track(voice));
        s.p.track_mut(voice).unwrap().input = TrackInput::Source(AudioSource::Track(drums));
        s.p.fit_routing();
        assert_eq!((s.input(drums), s.input(voice)), (TrackInput::Source(AudioSource::Track(voice)), TrackInput::None));
        let fitted = s.p.clone();
        s.p.fit_routing();
        assert!(s.p == fitted, "done again, it changes nothing");
    }

    #[test]
    fn a_track_that_is_listened_to_plays_on_for_that_muted_or_beside_a_solo() {
        let mut s = song();
        let (drums, synth, voice, back) = (s.drums, s.synth, s.voice, s.back);
        let group = s.p.group_tracks(&[drums]).unwrap();
        s.take(voice, AudioSource::Track(group)).unwrap();
        s.p.track_mut(voice).unwrap().monitor = Monitor::In;
        let hall = s.p.track_mut(drums).unwrap().send_mut(back).unwrap();
        hall.amount.value = hall.amount.default.max(0.5);
        assert!(hall.amount.value > hall.amount.normalize(Param::OFF));
        let open = |p: &Project| -> Vec<(Uid, Flow)> {
            let graph = p.graph();
            graph.edges.iter().zip(p.heard_along(&graph)).filter(|(e, open)| *open && e.firm).map(|(e, _)| (p.tracks[e.from].id, e.flow)).collect()
        };
        let audible = |p: &Project| p.tracks.iter().zip(p.audible()).filter(|(_, a)| *a).map(|(t, _)| t.id).collect::<Vec<_>>();
        // The group muted: the drums go on into it, and nowhere else.
        s.p.track_mut(group).unwrap().mute = true;
        assert_eq!(audible(&s.p), [synth, voice, back]);
        assert_eq!(open(&s.p), [(drums, Flow::Output), (synth, Flow::Output), (voice, Flow::Output), (back, Flow::Output)]);
        s.p.track_mut(group).unwrap().mute = false;
        // The voice soloed is heard with all it takes, which isn't heard itself.
        s.p.track_mut(voice).unwrap().solo = true;
        assert_eq!(audible(&s.p), [voice]);
        assert_eq!(open(&s.p), [(drums, Flow::Output), (voice, Flow::Output), (group, Flow::Input)]);
        // Something else soloed, the group is still fed, for the voice to be recorded.
        s.p.track_mut(voice).unwrap().solo = false;
        s.p.track_mut(synth).unwrap().solo = true;
        assert_eq!(open(&s.p), [(drums, Flow::Output), (synth, Flow::Output), (group, Flow::Input)]);
        assert_eq!(audible(&s.p), [synth]);
        // The drums soloed, what takes their group's sound isn't heard.
        s.p.track_mut(synth).unwrap().solo = false;
        s.p.track_mut(drums).unwrap().solo = true;
        assert_eq!(audible(&s.p), [group, drums, back]);
    }

    #[test]
    fn what_stands_in_for_a_plugin_takes_its_place_as_a_source_too() {
        let mut s = song();
        let (id, stand_in) = (s.p.new_id(), s.p.new_id());
        let mut plugin = Device::create("EQ", id).unwrap();
        plugin.plugin = Some(crate::model::PluginRef { format: crate::model::PluginFormat::Clap, id: "not.here".into(), path: "/none".into(), state: None });
        let track = s.p.track_mut(s.synth).unwrap();
        track.devices.push(plugin);
        track.set_stand_in(id, Some(Device::create("EQ", stand_in).unwrap()));
        s.take(s.voice, AudioSource::Device(id)).unwrap();
        assert_eq!(s.p.outlets()[1].within.len(), 4, "it is the plugin that is chosen");
        s.p.keep_stand_in(id);
        s.p.fit_routing();
        assert_eq!(s.input(s.voice), TrackInput::Source(AudioSource::Device(stand_in)));
    }
}
