//! What an Audio modulator follows: a sound, a band of it, and how its level becomes how far the
//! modulator is (see `audio::follow`, which does it).

use std::collections::{HashMap, HashSet};

use super::device::{Curve, Param};
use super::{AudioSource, Device, Flow, Modulator, Outlet, Track, Uid};

/// Its settings' places in `Follow::params`.
pub const LOW: usize = 0;
pub const HIGH: usize = 1;
pub const BY: usize = 2;
pub const GAIN: usize = 3;
pub const THRESHOLD: usize = 4;
pub const RANGE: usize = 5;
pub const ATTACK: usize = 6;
pub const HOLD: usize = 7;
pub const RELEASE: usize = 8;
pub const SMOOTH: usize = 9;

/// What its settings are called, by their places.
pub const SETTINGS: [&str; 10] = ["Low Cut", "High Cut", "Follow", "Gain", "Threshold", "Range", "Attack", "Hold", "Release", "Smooth"];

/// What `BY` has it follow: how loud the sound is, or each hit in it.
pub const HITS: f32 = 1.0;

/// The ends of what is heard, where a band lets everything past that end through.
pub const LOWEST: f32 = 20.0;
pub const HIGHEST: f32 = 20000.0;

/// The bands to pick, each with its limits in Hz: a kick and bass, what is sung and played over
/// them, and hats and air.
pub const BANDS: [(&str, f32, f32); 4] = [("All", LOWEST, HIGHEST), ("Low", LOWEST, 150.0), ("Mid", 250.0, 2500.0), ("High", 5000.0, HIGHEST)];

/// What an Audio modulator follows and how.
#[derive(Clone, PartialEq, Debug)]
pub struct Follow {
    /// The sound, one on its own track too; None is that track's: what reaches its device for an
    /// audio effect, else what the track's devices make of it, before the fader.
    pub from: Option<AudioSource>,
    pub params: Vec<Param>,
    pub now: Now,
}

/// How far an Audio modulator is, 0 to 1, by the sound now heard (see `Project::hear`): for the
/// picture and the panels, as the engine works out its own. It says nothing about the project.
#[derive(Clone, Copy, Debug, Default)]
pub struct Now(f32);

impl PartialEq for Now {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Now {
    pub fn get(self) -> f32 {
        self.0
    }
}

impl Default for Follow {
    fn default() -> Self {
        let params = vec![
            Param::with_curve(SETTINGS[LOW], LOWEST, HIGHEST, LOWEST, "Hz", Curve::Log),
            Param::with_curve(SETTINGS[HIGH], LOWEST, HIGHEST, HIGHEST, "Hz", Curve::Log),
            Param::choice(SETTINGS[BY], &["Level", "Hits"], 0),
            Param::new(SETTINGS[GAIN], -24.0, 36.0, 0.0, "dB"),
            Param::new(SETTINGS[THRESHOLD], -80.0, 0.0, -40.0, "dB"),
            Param::new(SETTINGS[RANGE], 0.0, 60.0, 40.0, "dB"),
            Param::with_curve(SETTINGS[ATTACK], 0.0, 500.0, 5.0, "ms", Curve::Square),
            Param::with_curve(SETTINGS[HOLD], 0.0, 1000.0, 0.0, "ms", Curve::Square),
            Param::with_curve(SETTINGS[RELEASE], 1.0, 5000.0, 200.0, "ms", Curve::Square),
            Param::with_curve(SETTINGS[SMOOTH], 0.0, 500.0, 0.0, "ms", Curve::Square),
        ];
        Self { from: None, params, now: Now::default() }
    }
}

impl Follow {
    /// A setting in its own units.
    pub fn value(&self, index: usize) -> f32 {
        self.params[index].denormalize(self.params[index].value)
    }

    pub fn set(&mut self, index: usize, value: f32) {
        let p = &mut self.params[index];
        p.value = p.normalize(value);
    }

    /// The band it follows among `BANDS`; None with limits of its own.
    pub fn band(&self) -> Option<usize> {
        let is = |index: usize, hz: f32| self.params[index].same(self.params[index].value, self.params[index].normalize(hz));
        BANDS.iter().position(|(_, low, high)| is(LOW, *low) && is(HIGH, *high))
    }

    pub fn set_band(&mut self, band: usize) {
        let (_, low, high) = BANDS[band];
        self.set(LOW, low);
        self.set(HIGH, high);
    }
}

/// How far each Audio modulator is, 0 to 1, by its device and its id there, as the sound now heard
/// has it (see `heard::Heard`); one not in it is at rest.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Followed(HashMap<(Uid, u32), f32>);

impl Followed {
    pub fn at(&self, device: Uid, modulator: u32) -> f32 {
        self.0.get(&(device, modulator)).copied().unwrap_or(0.0)
    }

    pub fn set(&mut self, device: Uid, modulator: u32, value: f32) {
        self.0.insert((device, modulator), value);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl Track {
    /// What on it listens to a sound for something other than its own: its devices' Audio modulators
    /// that follow one, then its Visualizers that draw one (with no modulator). Each with what is
    /// picked for it, None being the track's own.
    pub fn ears(&self) -> impl Iterator<Item = (&Device, Option<&Modulator>, Option<AudioSource>)> {
        let modulators = self.devices.iter().flat_map(|d| d.modulators.iter().map(move |m| (d, m))).filter(|(_, m)| m.source == super::ModSource::Audio);
        let visualizers = self.devices.iter().filter(|d| d.on() && d.draws_sound());
        modulators.map(|(d, m)| (d, Some(m), d.followed(m))).chain(visualizers.map(|d| (d, None, d.sidechain)))
    }
}

impl Track {
    /// Whether any of its devices plays films as samples.
    pub fn plays_films(&self) -> bool {
        self.devices.iter().any(|d| d.on() && d.plays_films())
    }

    /// Whether its picture goes by what is heard: by a sound something on it listens to, or as a
    /// film on it is played.
    pub fn goes_by_sound(&self) -> bool {
        self.plays_films() || self.ears().next().is_some()
    }
}

impl super::Project {
    /// What an Audio modulator or a Visualizer on the track `track` can listen to: all there is, on
    /// that track too. None where it has neither.
    pub fn ear_sources(&self, track: Uid) -> Vec<Outlet> {
        let listens = |d: &Device| d.draws_sound() || d.modulators.iter().any(|m| m.source == super::ModSource::Audio);
        let any = self.tracks.iter().chain(std::iter::once(&self.master)).any(|t| t.id == track && t.devices.iter().any(listens));
        if any { self.outlets() } else { Vec::new() }
    }

    /// The tracks whose sound is followed or drawn on those `on` picks, or plays films there, with the
    /// ones it is made of: all that gets to them, by whichever way.
    pub fn heard_tracks(&self, on: impl Fn(&Track) -> bool) -> HashSet<Uid> {
        let graph = self.graph();
        let picked = self.tracks.iter().chain(std::iter::once(&self.master)).enumerate().filter(|(_, t)| on(t));
        let mut next: Vec<usize> = picked.flat_map(|(i, t)| t.ears().filter_map(move |(.., from)| from.map_or(Some(i), |from| self.source_track(from))).chain(t.plays_films().then_some(i))).collect();
        let mut found = vec![false; self.tracks.len() + 1];
        while let Some(n) = next.pop() {
            if !std::mem::replace(&mut found[n], true) {
                // What is off is loose, as is what only listens, which does all the same.
                let comes = graph.edges.iter().filter(|e| e.to == n && (e.firm || matches!(e.flow, Flow::Key(_) | Flow::Ear(_))));
                next.extend(comes.map(|e| e.from));
            }
        }
        self.tracks.iter().zip(found).filter(|(_, found)| *found).map(|(t, _)| t.id).collect()
    }

    /// Puts every Audio modulator where the sound now heard has it.
    pub fn hear(&mut self, followed: &Followed) {
        for device in self.tracks.iter_mut().chain(std::iter::once(&mut self.master)).flat_map(|t| &mut t.devices) {
            for m in device.modulators.iter_mut().filter(|m| m.source == super::ModSource::Audio) {
                m.follow.now = Now(followed.at(device.id, m.id));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_band_is_known_by_its_limits() {
        let mut follow = Follow::default();
        assert_eq!(follow.band(), Some(0), "all of it to start");
        for band in 0..BANDS.len() {
            follow.set_band(band);
            assert_eq!(follow.band(), Some(band));
        }
        follow.set(LOW, 700.0);
        assert_eq!(follow.band(), None);
        assert!((follow.value(LOW) - 700.0).abs() < 0.1);
    }

    #[test]
    fn what_is_heard_takes_in_all_it_is_made_of() {
        use super::super::{Monitor, Project, TrackInput};
        let mut p = Project::empty();
        let ids: Vec<Uid> = ["Kick", "Bass", "Bus", "In the bus", "Picture", "Other"].map(|n| p.add_track(n)).to_vec();
        p.track_mut(ids[2]).unwrap().group = true;
        p.track_mut(ids[3]).unwrap().parent = Some(ids[2]);
        assert!(p.heard_tracks(|_| true).is_empty());
        let mut ducker = Device::create("Ducker", p.new_id()).unwrap();
        ducker.sidechain = Some(AudioSource::Track(ids[0]));
        p.track_mut(ids[3]).unwrap().devices.push(ducker);
        let mut transform = Device::create("Transform", p.new_id()).unwrap();
        transform.add_modulator(Modulator::audio(Some(AudioSource::Track(ids[2])), Vec::new()));
        p.track_mut(ids[4]).unwrap().devices.push(transform);
        assert_eq!(p.heard_tracks(|_| true), HashSet::from([ids[2], ids[3], ids[0]]), "the bus, what is in it, and what keys that");
        assert!(p.heard_tracks(|t| t.id == ids[0]).is_empty());
        let mut visualizer = Device::create("Visualizer", p.new_id()).unwrap();
        visualizer.enabled = false;
        p.track_mut(ids[5]).unwrap().devices.push(visualizer);
        assert!(!p.heard_tracks(|_| true).contains(&ids[5]), "one switched off draws nothing");
        p.track_mut(ids[5]).unwrap().devices[0].enabled = true;
        assert!(p.heard_tracks(|_| true).contains(&ids[5]), "its own track");
        // One device on a track, which plays what it takes from another while that is let through.
        let kicks = p.track(ids[3]).unwrap().devices[0].id;
        p.track_mut(ids[5]).unwrap().devices[0].sidechain = Some(AudioSource::Device(kicks));
        p.set_input(p.track_index(ids[3]).unwrap(), TrackInput::Source(AudioSource::Track(ids[1]))).unwrap();
        for (monitor, all) in [(Monitor::Off, vec![ids[3], ids[0]]), (Monitor::In, vec![ids[3], ids[0], ids[1]])] {
            p.track_mut(ids[3]).unwrap().monitor = monitor;
            assert_eq!(p.heard_tracks(|t| t.id == ids[5]), HashSet::from_iter(all));
        }
    }
}
