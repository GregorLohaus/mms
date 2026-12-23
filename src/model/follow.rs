//! What an Audio modulator follows: a sound, a band of it, and how its level becomes how far the
//! modulator is (see `audio::follow`, which does it).

use std::collections::{HashMap, HashSet};

use super::device::{Curve, Param, Sidechain};
use super::{Track, Uid};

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
    /// The sound, as a device's sidechain is chosen; None is its own track's: what reaches its
    /// device for an audio effect, else what the track's devices make of it, before the fader.
    pub from: Option<Sidechain>,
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

impl super::Project {
    /// The tracks whose sound is followed or drawn on those `on` picks, with the ones it is made of:
    /// a group's members, what is sent to a return, and whatever their devices take in for a
    /// sidechain or follow themselves.
    pub fn heard_tracks(&self, on: impl Fn(&Track) -> bool) -> HashSet<Uid> {
        let source = |from: Sidechain| match from {
            Sidechain::Track(id) => Some(id),
            Sidechain::Chain(branch) => self.tracks.iter().find(|t| t.devices.iter().any(|d| d.id == branch.source)).map(|t| t.id),
        };
        let followed = |t: &Track| t.devices.iter().flat_map(|d| d.follows()).filter_map(|from| from.map_or(Some(t.id), source)).collect::<Vec<_>>();
        let mut next: Vec<Uid> = self.tracks.iter().chain(std::iter::once(&self.master)).filter(|t| on(t)).flat_map(followed).collect();
        let mut found = HashSet::new();
        while let Some(id) = next.pop() {
            // The master's is made of all of them.
            if id == self.master.id {
                return self.tracks.iter().map(|t| t.id).collect();
            }
            let Some(track) = self.track(id).filter(|_| found.insert(id)) else { continue };
            next.extend(self.tracks.iter().filter(|t| t.parent == Some(id) || t.sends_to(id)).map(|t| t.id));
            next.extend(track.devices.iter().filter_map(|d| source(d.sidechain?)));
            next.extend(followed(track));
        }
        found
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
        use super::super::{Device, Modulator, Project};
        let mut p = Project::empty();
        let ids: Vec<Uid> = ["Kick", "Bass", "Bus", "In the bus", "Picture", "Other"].map(|n| p.add_track(n)).to_vec();
        p.track_mut(ids[2]).unwrap().group = true;
        p.track_mut(ids[3]).unwrap().parent = Some(ids[2]);
        assert!(p.heard_tracks(|_| true).is_empty());
        let mut ducker = Device::create("Ducker", p.new_id()).unwrap();
        ducker.sidechain = Some(Sidechain::Track(ids[0]));
        p.track_mut(ids[3]).unwrap().devices.push(ducker);
        let mut transform = Device::create("Transform", p.new_id()).unwrap();
        transform.add_modulator(Modulator::audio(Some(Sidechain::Track(ids[2])), Vec::new()));
        p.track_mut(ids[4]).unwrap().devices.push(transform);
        assert_eq!(p.heard_tracks(|_| true), HashSet::from([ids[2], ids[3], ids[0]]), "the bus, what is in it, and what keys that");
        assert!(p.heard_tracks(|t| t.id == ids[0]).is_empty());
        let mut visualizer = Device::create("Visualizer", p.new_id()).unwrap();
        visualizer.enabled = false;
        p.track_mut(ids[5]).unwrap().devices.push(visualizer);
        assert!(!p.heard_tracks(|_| true).contains(&ids[5]), "one switched off draws nothing");
        p.track_mut(ids[5]).unwrap().devices[0].enabled = true;
        assert!(p.heard_tracks(|_| true).contains(&ids[5]), "its own track");
    }
}
