mod automation;
mod clip;
mod device;
mod settings;

pub use automation::{AutomationLane, AutomationPoint, ParamTarget};
pub use clip::{Clip, ClipContent, ClipKind, CompSegment, MidiData, Note, Take, PictureMode, StretchMode, WarpMarker, fresh_note_id, split_note, warp_beat, warp_source};
pub use device::{Device, DeviceKind, Param, PluginFormat, PluginRef};
pub use settings::{AudioExport, Settings, default_roots};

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

    pub fn insert_device(&mut self, device: Device) {
        let rank = |k: DeviceKind| DeviceKind::ALL.iter().position(|x| *x == k).unwrap_or(0);
        let new = rank(device.kind);
        let at = self
            .devices
            .iter()
            .rposition(|d| rank(d.kind) <= new)
            .map_or(0, |i| i + 1);
        self.devices.insert(at, device);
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
    pub settings: Settings,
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
            settings: Settings::default(),
        };
        project.master.id = project.new_id();
        project
    }

    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    pub fn reserve_ids(&mut self, next: u64) {
        self.next_id = self.next_id.max(next);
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

    pub fn track_index(&self, id: Uid) -> Option<usize> {
        self.tracks.iter().position(|t| t.id == id)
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

    pub fn split_clip(&mut self, id: Uid, beat: f64) -> Option<Uid> {
        let (t, c) = self.locate_clip(id)?;
        let clip = self.tracks[t].clips[c].clone();
        if beat <= clip.start + 1e-9 || beat >= clip.end() - 1e-9 {
            return None;
        }
        let mut right = clip.trimmed(beat, clip.end())?;
        right.id = self.new_id();
        let new = right.id;
        self.tracks[t].clips[c].length = beat - clip.start;
        self.tracks[t].clips.insert(c + 1, right);
        Some(new)
    }

    pub fn split_at(&mut self, beat: f64, ids: &[Uid]) -> Vec<Uid> {
        ids.iter().filter_map(|id| self.split_clip(*id, beat)).collect()
    }

    pub fn clips_in_range(&self, start: f64, end: f64, tracks: &[Uid]) -> Vec<Uid> {
        self.tracks
            .iter()
            .filter(|t| tracks.contains(&t.id))
            .flat_map(|t| &t.clips)
            .filter(|c| c.start < end && c.end() > start)
            .map(|c| c.id)
            .collect()
    }

    pub fn delete_range(&mut self, start: f64, end: f64, tracks: &[Uid]) {
        for id in self.clips_in_range(start, end, tracks) {
            self.split_clip(id, end);
            if let Some(right) = self.split_clip(id, start) {
                self.remove_clips(&[right]);
            } else if let Some(clip) = self.clip(id)
                && clip.start >= start - 1e-9
                && clip.end() <= end + 1e-9
            {
                self.remove_clips(&[id]);
            }
        }
    }

    pub fn duplicate_range(&mut self, start: f64, end: f64, tracks: &[Uid]) -> Vec<Uid> {
        let len = end - start;
        let mut out = Vec::new();
        for t in 0..self.tracks.len() {
            if !tracks.contains(&self.tracks[t].id) {
                continue;
            }
            let copies: Vec<Clip> = self.tracks[t]
                .clips
                .iter()
                .filter_map(|c| c.trimmed(start, end))
                .collect();
            for mut copy in copies {
                copy.id = self.new_id();
                copy.start += len;
                out.push(copy.id);
                self.tracks[t].clips.push(copy);
            }
        }
        out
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

    pub fn media_clip(&mut self, path: &std::path::Path, start: f64, length: f64) -> Option<Clip> {
        let kind = ClipKind::from_path(path)?;
        let mut clip = self.new_clip(kind, start, length);
        if let Some(stem) = path.file_stem() {
            clip.name = stem.to_string_lossy().into_owned();
        }
        if let ClipContent::Audio(media) | ClipContent::Video(media) = &mut clip.content {
            media.path = Some(path.to_path_buf());
        }
        Some(clip)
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
        p.settings.browser_roots = default_roots();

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
                m.add(Note::new(36, b, 0.25, 0.9));
                if i % 2 == 1 {
                    m.add(Note::new(38, b, 0.25, 0.8));
                }
                m.add(Note::new(42, b + 0.5, 0.25, 0.5));
            }
        }
        let synth = p.new_id();
        let comp = p.new_id();
        let t = p.track_mut(drums).unwrap();
        t.clips.push(kick);
        t.devices.push(Device::create("Drum Synth", synth).unwrap());
        t.devices.push(Device::create("Compressor", comp).unwrap());

        let mut line = p.new_clip(ClipKind::Midi, 8.0, 16.0);
        line.name = "Bassline".into();
        if let ClipContent::Midi(m) = &mut line.content {
            let pattern = [48u8, 48, 55, 53, 48, 48, 51, 53];
            for (i, pitch) in pattern.iter().cycle().take(32).enumerate() {
                m.add(Note::new(*pitch, i as f64 * 0.5, 0.4, 0.75));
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
            AutomationPoint::new(8.0, 0.45),
            AutomationPoint::new(16.0, 0.8),
            AutomationPoint::new(20.0, 0.6),
            AutomationPoint::new(24.0, 0.9),
        ];
        t.automation_open = true;

        let mut chords = p.new_clip(ClipKind::Midi, 0.0, 16.0);
        chords.name = "Chords".into();
        if let ClipContent::Midi(m) = &mut chords.content {
            let progression = [[60u8, 63, 67], [58, 62, 65], [56, 60, 63], [55, 58, 62]];
            for (i, chord) in progression.iter().enumerate() {
                for pitch in chord {
                    m.add(Note::new(*pitch, i as f64 * 4.0, 3.5, 0.6));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::clip::MidiData;

    fn project() -> (Project, Uid, Uid) {
        let mut p = Project::empty();
        let t = p.add_track("A");
        let clip = p.new_clip(ClipKind::Video, 4.0, 8.0);
        let id = clip.id;
        p.track_mut(t).unwrap().clips.push(clip);
        (p, t, id)
    }

    #[test]
    fn split_clip_keeps_content_aligned() {
        let (mut p, _, id) = project();
        let right = p.split_clip(id, 6.0).unwrap();
        let (l, r) = (p.clip(id).unwrap(), p.clip(right).unwrap());
        assert_eq!((l.start, l.length, l.offset), (4.0, 2.0, 0.0));
        assert_eq!((r.start, r.length, r.offset), (6.0, 6.0, 2.0));
        assert!(p.split_clip(id, 4.0).is_none());
        assert!(p.split_clip(id, 99.0).is_none());
    }

    #[test]
    fn delete_range_trims_splits_and_removes() {
        let (mut p, t, id) = project();
        p.delete_range(6.0, 8.0, &[t]);
        let clips = &p.track(t).unwrap().clips;
        let spans: Vec<(f64, f64, f64)> = clips.iter().map(|c| (c.start, c.end(), c.offset)).collect();
        assert_eq!(spans, vec![(4.0, 6.0, 0.0), (8.0, 12.0, 4.0)]);
        assert_eq!(clips[0].id, id);
        p.delete_range(0.0, 100.0, &[t]);
        assert!(p.track(t).unwrap().clips.is_empty());
    }

    #[test]
    fn delete_range_ignores_other_tracks() {
        let (mut p, _, id) = project();
        let other = p.add_track("B");
        p.delete_range(0.0, 100.0, &[other]);
        assert!(p.clip(id).is_some());
    }

    #[test]
    fn duplicate_range_copies_after_range() {
        let (mut p, t, _) = project();
        let new = p.duplicate_range(2.0, 6.0, &[t]);
        assert_eq!(new.len(), 1);
        let c = p.clip(new[0]).unwrap();
        assert_eq!((c.start, c.length, c.offset), (8.0, 2.0, 0.0));
    }

    #[test]
    fn split_note_preserves_total_length() {
        let mut m = MidiData::default();
        m.add(Note::new(60, 1.0, 2.0, 0.5));
        let id = split_note(&mut m.notes, 0, 1.5).unwrap();
        assert_eq!(m.notes[0].length, 0.5);
        let right = m.notes.iter().find(|n| n.id == id).unwrap();
        assert_eq!((right.start, right.length), (1.5, 1.5));
        assert_ne!(right.id, m.notes[0].id);
    }
}

#[cfg(test)]
mod warp_tests {
    use super::*;
    use crate::model::clip::MediaRef;

    #[test]
    fn warp_map_interpolates_and_inverts() {
        let mut m = MediaRef { stretch: StretchMode::Tonal, ..Default::default() };
        m.ensure_markers(8.0, 0.5);
        assert_eq!(m.source_at(4.0, 0.5), 2.0);
        let id = m.add_marker(4.0, 0.5).unwrap();
        m.move_marker(id, 2.0);
        assert!((m.source_at(2.0, 0.5) - 2.0).abs() < 1e-9);
        assert!((m.source_at(1.0, 0.5) - 1.0).abs() < 1e-9);
        assert!((m.source_at(5.0, 0.5) - 3.0).abs() < 1e-9);
        for beat in [0.0, 0.7, 2.0, 3.3, 7.9, 10.0] {
            let s = m.source_at(beat, 0.5);
            assert!((m.beat_at(s, 0.5) - beat).abs() < 1e-9, "{beat}");
        }
        m.move_marker(id, 100.0);
        assert!(m.markers[1].beat < m.markers[2].beat);
        m.stretch = StretchMode::Off;
        assert_eq!(m.source_at(4.0, 0.5), 2.0);
    }

    #[test]
    fn warp_to_beats_puts_downbeats_on_bar_lines() {
        let bpm = 97.0;
        let spb = 60.0 / bpm;
        let beats: Vec<f64> = (0..16).map(|k| 1.3 + k as f64 * spb).collect();
        let mut m = MediaRef::default();
        let end = m.warp_to_beats(&beats, 2, bpm, 4, 1.3 + 16.0 * spb);
        assert_eq!(m.stretch, StretchMode::Stretch);
        let first = m.markers[0].beat;
        assert!(first >= 1.3 * bpm / 60.0);
        assert_eq!((m.markers[2].beat as i64) % 4, 0);
        for (k, t) in beats.iter().enumerate() {
            assert!((m.beat_at(*t, 0.5) - (first + k as f64)).abs() < 1e-9);
        }
        assert!((end - (first + 16.0)).abs() < 1e-9);
    }

    #[test]
    fn quantize_snaps_transients_to_grid() {
        let mut m = MediaRef::default();
        let spb = 0.5;
        let transients = [0.52, 0.98, 1.27, 2.01, 3.3];
        let n = m.quantize(&transients, 8.0, 1.0, 1.0, spb);
        assert_eq!(n, 5);
        assert_eq!(m.stretch, StretchMode::Stretch);
        for t in [0.52, 0.98, 2.01] {
            let beat = m.beat_at(t, spb);
            assert!((beat - beat.round()).abs() < 1e-9, "{t} -> {beat}");
        }
        let half = MediaRef::default().quantize(&[0.55], 8.0, 1.0, 0.5, spb);
        assert_eq!(half, 1);
        let mut h = MediaRef::default();
        h.quantize(&[0.55], 8.0, 1.0, 0.5, spb);
        assert!((h.beat_at(0.55, spb) - 1.05).abs() < 1e-9);
        assert!(h.markers.windows(2).all(|w| w[0].beat < w[1].beat && w[0].source < w[1].source));
    }
}
