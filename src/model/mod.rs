mod automation;
mod clip;
mod device;

pub use automation::{AutomationLane, AutomationPoint, ParamTarget};
pub use clip::{Clip, ClipContent, ClipKind, Note};
pub use device::{Device, DeviceKind, Param};

use eframe::egui::Color32;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
pub struct Uid(pub u64);

pub const PALETTE: [Color32; 10] = [
    Color32::from_rgb(232, 96, 64),
    Color32::from_rgb(236, 160, 60),
    Color32::from_rgb(214, 200, 72),
    Color32::from_rgb(120, 196, 88),
    Color32::from_rgb(64, 190, 160),
    Color32::from_rgb(70, 160, 230),
    Color32::from_rgb(120, 120, 236),
    Color32::from_rgb(176, 102, 226),
    Color32::from_rgb(228, 96, 170),
    Color32::from_rgb(150, 150, 150),
];

#[derive(Clone, PartialEq, Debug)]
pub struct Track {
    pub id: Uid,
    pub name: String,
    pub color: Color32,
    pub clips: Vec<Clip>,
    pub devices: Vec<Device>,
    pub automation: Vec<AutomationLane>,
    pub volume: Param,
    pub pan: Param,
    pub mute: bool,
    pub solo: bool,
    pub arm: bool,
    pub height: f32,
    pub automation_open: bool,
}

impl Track {
    pub fn new(id: Uid, name: impl Into<String>, color: Color32) -> Self {
        Self {
            id,
            name: name.into(),
            color,
            clips: Vec::new(),
            devices: Vec::new(),
            automation: Vec::new(),
            volume: Param::new("Volume", -60.0, 6.0, 0.0, "dB"),
            pan: Param::new("Pan", -100.0, 100.0, 0.0, "%"),
            mute: false,
            solo: false,
            arm: false,
            height: 64.0,
            automation_open: false,
        }
    }

    pub fn param(&self, target: ParamTarget) -> Option<&Param> {
        match target {
            ParamTarget::Volume => Some(&self.volume),
            ParamTarget::Pan => Some(&self.pan),
            ParamTarget::Device { device, param } => self
                .devices
                .iter()
                .find(|d| d.id == device)
                .and_then(|d| d.params.get(param)),
        }
    }

    pub fn param_mut(&mut self, target: ParamTarget) -> Option<&mut Param> {
        match target {
            ParamTarget::Volume => Some(&mut self.volume),
            ParamTarget::Pan => Some(&mut self.pan),
            ParamTarget::Device { device, param } => self
                .devices
                .iter_mut()
                .find(|d| d.id == device)
                .and_then(|d| d.params.get_mut(param)),
        }
    }

    pub fn param_label(&self, target: ParamTarget) -> String {
        match target {
            ParamTarget::Volume => "Volume".into(),
            ParamTarget::Pan => "Pan".into(),
            ParamTarget::Device { device, param } => {
                match self.devices.iter().find(|d| d.id == device) {
                    Some(d) => match d.params.get(param) {
                        Some(p) => format!("{} · {}", d.name, p.name),
                        None => d.name.clone(),
                    },
                    None => "Missing".into(),
                }
            }
        }
    }

    pub fn lane_index(&self, target: ParamTarget) -> Option<usize> {
        self.automation.iter().position(|l| l.target == target)
    }

    pub fn ensure_lane(&mut self, target: ParamTarget) -> usize {
        match self.lane_index(target) {
            Some(i) => i,
            None => {
                self.automation.push(AutomationLane::new(target));
                self.automation.len() - 1
            }
        }
    }

    pub fn automated_value(&self, target: ParamTarget, beat: f64) -> Option<f32> {
        self.automation
            .iter()
            .find(|l| l.target == target)
            .and_then(|l| l.value_at(beat))
    }

    pub fn remove_device(&mut self, id: Uid) {
        self.devices.retain(|d| d.id != id);
        self.automation
            .retain(|l| !matches!(l.target, ParamTarget::Device { device, .. } if device == id));
    }

    pub fn total_height(&self, lane_height: f32) -> f32 {
        if self.automation_open {
            self.height + lane_height * self.automation.len() as f32
        } else {
            self.height
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Project {
    next_id: u64,
    pub tempo: f64,
    pub beats_per_bar: u32,
    pub tracks: Vec<Track>,
    pub master: Track,
    pub loop_range: (f64, f64),
}

impl Project {
    pub fn empty() -> Self {
        let mut project = Self {
            next_id: 1,
            tempo: 120.0,
            beats_per_bar: 4,
            tracks: Vec::new(),
            master: Track::new(Uid(0), "Master", Color32::from_gray(180)),
            loop_range: (0.0, 16.0),
        };
        project.master.id = project.new_id();
        project
    }

    pub fn new_id(&mut self) -> Uid {
        let id = Uid(self.next_id);
        self.next_id += 1;
        id
    }

    pub fn add_track(&mut self, name: impl Into<String>) -> Uid {
        let id = self.new_id();
        let color = PALETTE[self.tracks.len() % PALETTE.len()];
        self.tracks.push(Track::new(id, name, color));
        id
    }

    pub fn track(&self, id: Uid) -> Option<&Track> {
        if self.master.id == id {
            return Some(&self.master);
        }
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn track_mut(&mut self, id: Uid) -> Option<&mut Track> {
        if self.master.id == id {
            return Some(&mut self.master);
        }
        self.tracks.iter_mut().find(|t| t.id == id)
    }

    pub fn locate_clip(&self, id: Uid) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(ti, t)| {
            t.clips.iter().position(|c| c.id == id).map(|ci| (ti, ci))
        })
    }

    pub fn clip(&self, id: Uid) -> Option<&Clip> {
        self.locate_clip(id).map(|(t, c)| &self.tracks[t].clips[c])
    }

    pub fn clip_mut(&mut self, id: Uid) -> Option<&mut Clip> {
        self.locate_clip(id)
            .map(|(t, c)| &mut self.tracks[t].clips[c])
    }

    pub fn clip_track(&self, id: Uid) -> Option<&Track> {
        self.locate_clip(id).map(|(t, _)| &self.tracks[t])
    }

    pub fn move_clip_to_track(&mut self, id: Uid, track: usize) {
        if let Some((from, ci)) = self.locate_clip(id)
            && from != track
            && track < self.tracks.len()
        {
            let clip = self.tracks[from].clips.remove(ci);
            self.tracks[track].clips.push(clip);
        }
    }

    pub fn remove_clips(&mut self, ids: &[Uid]) {
        for track in &mut self.tracks {
            track.clips.retain(|c| !ids.contains(&c.id));
        }
    }

    pub fn duplicate_clips(&mut self, ids: &[Uid]) -> Vec<Uid> {
        let mut clips: Vec<(usize, Clip)> = ids
            .iter()
            .filter_map(|id| self.locate_clip(*id))
            .map(|(t, c)| (t, self.tracks[t].clips[c].clone()))
            .collect();
        let Some(min) = clips.iter().map(|(_, c)| c.start).reduce(f64::min) else {
            return Vec::new();
        };
        let max = clips
            .iter()
            .map(|(_, c)| c.end())
            .fold(f64::MIN, f64::max);
        let shift = max - min;
        let mut new_ids = Vec::new();
        for (t, clip) in &mut clips {
            clip.id = self.new_id();
            clip.start += shift;
            new_ids.push(clip.id);
            self.tracks[*t].clips.push(clip.clone());
        }
        new_ids
    }

    pub fn new_clip(&mut self, kind: ClipKind, start: f64, length: f64) -> Clip {
        let id = self.new_id();
        let count = self
            .tracks
            .iter()
            .flat_map(|t| &t.clips)
            .filter(|c| c.kind() == kind)
            .count();
        Clip::new(id, format!("{} {}", kind.label(), count + 1), kind, start, length)
    }

    pub fn end_beat(&self) -> f64 {
        self.tracks
            .iter()
            .flat_map(|t| &t.clips)
            .map(|c| c.end())
            .fold(0.0, f64::max)
    }

    pub fn beats_to_seconds(&self, beats: f64) -> f64 {
        beats * 60.0 / self.tempo
    }

    pub fn demo() -> Self {
        let mut p = Self::empty();
        p.tempo = 124.0;

        let drums = p.add_track("Drums");
        let bass = p.add_track("Bass");
        let keys = p.add_track("Keys");
        let vox = p.add_track("Vocals");
        let visuals = p.add_track("Visuals");

        let mut kick = p.new_clip(ClipKind::Midi, 0.0, 16.0);
        kick.name = "Beat".into();
        if let ClipContent::Midi(m) = &mut kick.content {
            for i in 0..16 {
                let b = i as f64;
                m.notes.push(Note::new(36, b, 0.25, 0.9));
                if i % 2 == 1 {
                    m.notes.push(Note::new(38, b, 0.25, 0.8));
                }
                m.notes.push(Note::new(42, b + 0.5, 0.25, 0.5));
            }
        }
        let synth = p.new_id();
        let comp = p.new_id();
        let t = p.track_mut(drums).unwrap();
        t.clips.push(kick);
        t.devices.push(Device::create("Sampler", synth).unwrap());
        t.devices.push(Device::create("Compressor", comp).unwrap());

        let mut line = p.new_clip(ClipKind::Midi, 8.0, 16.0);
        line.name = "Bassline".into();
        if let ClipContent::Midi(m) = &mut line.content {
            let pattern = [36u8, 36, 43, 41, 36, 36, 39, 41];
            for (i, pitch) in pattern.iter().cycle().take(32).enumerate() {
                m.notes.push(Note::new(*pitch, i as f64 * 0.5, 0.4, 0.75));
            }
        }
        let poly = p.new_id();
        let delay = p.new_id();
        let t = p.track_mut(bass).unwrap();
        t.clips.push(line);
        t.devices.push(Device::create("Polysynth", poly).unwrap());
        t.devices.push(Device::create("Delay", delay).unwrap());
        let lane = t.ensure_lane(ParamTarget::Device { device: poly, param: 1 });
        t.automation[lane].points = vec![
            AutomationPoint::new(8.0, 0.2),
            AutomationPoint::new(16.0, 0.8),
            AutomationPoint::new(20.0, 0.5),
            AutomationPoint::new(24.0, 0.9),
        ];
        t.automation_open = true;

        let mut chords = p.new_clip(ClipKind::Midi, 0.0, 16.0);
        chords.name = "Chords".into();
        if let ClipContent::Midi(m) = &mut chords.content {
            let progression = [[60u8, 63, 67], [58, 62, 65], [56, 60, 63], [55, 58, 62]];
            for (i, chord) in progression.iter().enumerate() {
                for pitch in chord {
                    m.notes.push(Note::new(*pitch, i as f64 * 4.0, 3.5, 0.6));
                }
            }
        }
        let audio = p.new_clip(ClipKind::Audio, 16.0, 8.0);
        let poly2 = p.new_id();
        let reverb = p.new_id();
        let t = p.track_mut(keys).unwrap();
        t.clips.push(chords);
        t.clips.push(audio);
        t.devices.push(Device::create("Polysynth", poly2).unwrap());
        t.devices.push(Device::create("Reverb", reverb).unwrap());

        let mut take = p.new_clip(ClipKind::Audio, 4.0, 12.0);
        take.name = "Lead Take".into();
        let eq = p.new_id();
        let t = p.track_mut(vox).unwrap();
        t.clips.push(take);
        t.devices.push(Device::create("EQ", eq).unwrap());

        let intro = p.new_clip(ClipKind::Video, 0.0, 8.0);
        let mut main = p.new_clip(ClipKind::Video, 8.0, 16.0);
        main.name = "Main Loop".into();
        let transform = p.new_id();
        let grade = p.new_id();
        let t = p.track_mut(visuals).unwrap();
        t.clips.push(intro);
        t.clips.push(main);
        t.devices.push(Device::create("Transform", transform).unwrap());
        t.devices.push(Device::create("Color", grade).unwrap());
        let lane = t.ensure_lane(ParamTarget::Device { device: transform, param: 4 });
        t.automation[lane].points = vec![
            AutomationPoint::new(0.0, 0.0),
            AutomationPoint::new(4.0, 1.0),
            AutomationPoint::new(22.0, 1.0),
            AutomationPoint::new(24.0, 0.0),
        ];

        p
    }
}
