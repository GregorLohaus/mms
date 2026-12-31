pub mod amp;
pub mod arp;
pub mod auto_filter;
mod automation;
mod bank;
pub mod beat_repeat;
pub mod chord;
mod clip;
mod device;
mod device_board;
pub mod displace;
pub mod division;
pub mod drum_machine;
mod drawing;
pub mod dx7;
pub mod filter;
pub mod follow;
pub mod fm;
pub mod freeze;
pub mod fretboard;
pub mod gain;
mod graph;
pub mod harmonizer;
pub mod humanize;
pub mod ids;
mod input;
mod join;
mod keys;
mod launcher;
pub mod lfo;
pub mod mask;
pub mod melody;
mod meter;
pub mod organ;
mod modulator;
mod output_mix;
pub mod pattern;
pub mod note_echo;
pub mod phaser;
pub mod frequency_shifter;
pub mod note_ops;
mod ranges;
pub mod rotary;
mod returns;
pub mod sampler;
pub mod scale;
mod script;
mod source;
mod settings;
pub mod shaper;
mod slices;
pub mod strum;
mod time_ranges;
pub mod visualizer;
pub mod velocity;

pub use bank::Banked;
pub use input::{Monitor, Playing, TrackInput};
pub use launcher::{MIN_ROWS as MIN_LAUNCHER_ROWS, Slot, lap, looped};
#[cfg(test)]
pub use launcher::fill as launcher_fill;
pub use automation::{AutomationLane, AutomationPoint, AutomationShape, DEFAULT_HANDLES, ParamTarget, insert as insert_point, segment as automation_segment, sort as sort_points, value_at as automation_value, value_from as automation_from};
pub use clip::{comp, Sung, AudioTake, Clip, ClipContent, ClipKind, CompSegment, MediaRef, MidiData, Note, Shared, Take, PictureMode, StretchMode, WarpMarker, Curve, file_tempo, fit_tempo, format_tempo, named_tempo, tempo_of, ExpressionKind, curve_at, cut_note, fade_curve, fresh_note_id, simplify_curve, warp_source, write_curve_part, saved_markers};
pub use device::{Curve as ParamCurve, fits, Branch, ChainKind, Cycle, Device, Tuning, DeviceKind, Param, ParamScale, PluginFormat, PluginRef, VideoInput, Extra, ExtraCurve, acid, chorus, compressor, de_esser, delay, distortion, drum, duck, dynamic_eq, eq, gate, glow, key, kick, layer, limiter, lookahead, makeup, multiband, pitch_correct, pitch_shifter, poly, reverb, saturator, note_value, seconds_per_beat, tempo_from_beat, beats_to_seconds, seconds_to_beats, split, strings, time, transient, utility, vocoder, winds};
pub use device_board::DeviceBoard;
pub use script::Script;
pub use melody::{Correction, Heard, Melody, PitchEdit, PitchEdits, PitchNote};
pub use follow::{Follow, Followed};
pub use pattern::{Pattern, Row, Step};
pub use graph::{Edge, Flow, Graph};
pub use drawing::{Drawing, FRAME_ASPECT, Frame, Steady, Stroke};
pub use output_mix::OutputMix;
pub use meter::{Bars, Groove, SWING_UNIT, Section, Swing};
pub use modulator::{MAP_AMOUNT, Modulation, Modulator, Source as ModSource, lengths as mod_lengths, length_label as mod_length_label, parse_length as parse_mod_length};
pub use returns::TrackSend;
pub use ranges::{Material, SliceBoard};
pub use time_ranges::{TimeBoard, View};
pub use keys::{KeySources, Turn};
pub use source::{AudioSource, Outlet};
pub use scale::{NOTE_NAMES, Scale, ScaleKind, nearest_note};
pub use settings::{AudioExport, Settings, default_roots};
pub use slices::{Segment, Slice, Slices, Voice};

use std::collections::HashMap;

use eframe::egui::Color32;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Uid(pub u64);

/// "Bass" becomes "Bass 2", and "Bass 2" becomes "Bass 3".
fn numbered(name: &str) -> String {
    match name.rsplit_once(' ').and_then(|(base, n)| n.parse::<u32>().ok().map(|n| (base, n))) {
        Some((base, n)) => format!("{base} {}", n + 1),
        None => format!("{name} 2"),
    }
}

pub const PALETTE: [Color32; 10] = [
    Color32::from_rgb(204, 102, 102),
    Color32::from_rgb(222, 147, 95),
    Color32::from_rgb(240, 198, 116),
    Color32::from_rgb(181, 189, 104),
    Color32::from_rgb(138, 190, 183),
    Color32::from_rgb(88, 196, 173),
    Color32::from_rgb(129, 162, 190),
    Color32::from_rgb(178, 148, 187),
    Color32::from_rgb(195, 151, 216),
    Color32::from_rgb(197, 200, 198),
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
    /// Its output turned upside down, after its volume and pan: what it sends on is inverted.
    pub invert: bool,
    pub arm: bool,
    /// What it records and monitors: an audio input, or another track's sound.
    pub input: TrackInput,
    /// When it lets its input through to be heard.
    pub monitor: Monitor,
    pub height: f32,
    pub automation_open: bool,
    pub group: bool,
    /// It plays what the others send to it rather than clips (see `returns`).
    pub is_return: bool,
    /// What it sends to each return there is (see `Project::fit_routing`).
    pub sends: Vec<TrackSend>,
    pub parent: Option<Uid>,
    pub collapsed: bool,
    /// Its plugins run together in a process of their own rather than in mms.
    pub own_process: bool,
}

impl Track {
    /// The notes of the track's unmuted MIDI clips where they play, in song beats, sorted by start
    /// (see `Clip::laid_notes`), `keep` choosing among each clip's comped notes.
    pub fn laid_notes(&self, keep: &dyn Fn(Uid, u32) -> bool) -> Vec<Note> {
        let mut laid: Vec<Note> = self.clips.iter().filter(|c| !c.muted).flat_map(|c| c.laid_notes(&|id| keep(c.id, id))).collect();
        laid.sort_by(|a, b| a.start.total_cmp(&b.start));
        laid
    }

    pub fn new(id: Uid, name: impl Into<String>, color: Color32) -> Self {
        Self {
            id,
            name: name.into(),
            color,
            clips: Vec::new(),
            devices: Vec::new(),
            automation: Vec::new(),
            volume: Param::level("Volume", 0.0),
            pan: Param::new("Pan", -100.0, 100.0, 0.0, "%"),
            mute: false,
            invert: false,
            solo: false,
            arm: false,
            input: TrackInput::None,
            monitor: Monitor::Auto,
            height: 64.0,
            automation_open: false,
            own_process: false,
            group: false,
            is_return: false,
            sends: Vec::new(),
            parent: None,
            collapsed: false,
        }
    }

    pub fn param(&self, target: ParamTarget) -> Option<&Param> {
        match target {
            ParamTarget::Volume => Some(&self.volume),
            ParamTarget::Pan => Some(&self.pan),
            ParamTarget::Send(to) => self.send(to).map(|s| &s.amount),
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
            ParamTarget::Send(to) => self.send_mut(to).map(|s| &mut s.amount),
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
            ParamTarget::Send(to) => self.send(to).map_or("Missing".into(), |s| format!("Send · {}", s.amount.name)),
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

    /// The modulators on the track's devices that move `target`, with their amounts.
    pub fn modulations(&self, target: ParamTarget) -> impl Iterator<Item = (&Modulator, f32)> {
        self.devices.iter().flat_map(|d| &d.modulators).filter_map(move |m| Some((m, m.amount(target)?)))
    }

    /// The Audio modulators that move `target`, for the engine, which works out where they are: the
    /// device each is on, its id there and its amount.
    pub fn followers(&self, target: ParamTarget) -> impl Iterator<Item = (Uid, u32, f32)> {
        self.devices.iter().flat_map(|d| d.modulators.iter().map(|m| (d.id, m))).filter(|(_, m)| m.source == ModSource::Audio).filter_map(move |(d, m)| Some((d, m.id, m.amount(target)?)))
    }

    /// Where `target` is at `beat` when automation or modulators move it, normalized; None when
    /// it rests at its own value. Audio modulators are where the sound now heard has them (see
    /// `Project::hear`).
    pub fn live_value(&self, target: ParamTarget, beat: f64) -> Option<f32> {
        // Notes' expressions move it note by note, in their instrument, not here.
        self.moved_value(target, beat, |source| !source.per_note())
    }

    /// The same, moved by the modulators with one of the sources `by` picks.
    fn moved_value(&self, target: ParamTarget, beat: f64, by: impl Fn(ModSource) -> bool) -> Option<f32> {
        let automated = self.automated_value(target, beat);
        let mut moved = automated.is_some();
        let mut value = automated.or_else(|| self.param(target).map(|p| p.value))?;
        for (m, amount) in self.modulations(target).filter(|(m, _)| by(m.source)) {
            value += amount * m.value_at(beat);
            moved = true;
        }
        moved.then_some(value.clamp(0.0, 1.0))
    }

    /// How far what goes at `target`'s pace, in its own units per beat, has come from the song's start
    /// to `beat`. While automation or modulators move the pace it goes faster and slower with them;
    /// taken as its pace now times the beat, it would jump. So would it by a sound, of which there is
    /// only what is heard now, not what it was on the way: that doesn't move the pace.
    pub fn summed(&self, target: ParamTarget, beat: f64) -> f64 {
        /// How many beats go by between looks at a pace that moves.
        const STEP: f64 = 0.125;
        let Some(param) = self.param(target) else { return 0.0 };
        let known = |beat: f64| self.moved_value(target, beat, |source| source == ModSource::Cycle);
        let at = |beat: f64| param.denormalize(known(beat).unwrap_or(param.value)) as f64;
        if known(beat).is_none() {
            return at(beat) * beat;
        }
        let steps = (beat / STEP).floor().max(0.0);
        let left = beat - steps * STEP;
        (0..steps as usize).map(|k| at((k as f64 + 0.5) * STEP)).sum::<f64>() * STEP + at(steps * STEP + left * 0.5) * left
    }

    /// Whether a note's expression on this track moves `target` for that note alone (a parameter of
    /// an instrument that plays notes apart, mapped from one of its own modulators), rather than by
    /// the track's latest note's.
    pub fn moved_per_note(&self, d: usize, target: ParamTarget) -> bool {
        let device = &self.devices[d];
        matches!(target, ParamTarget::Device { device: id, param } if id == device.id && device.moves_per_note(param))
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

    /// Takes a device out, and the parallel chains on its outputs and what stands in for it with it.
    pub fn remove_device(&mut self, id: Uid) {
        let gone: Vec<Uid> = self.devices.iter().filter(|d| d.id == id || d.stands_in_for == Some(id) || d.branch.is_some_and(|b| b.source == id)).map(|d| d.id).collect();
        let gone = |device: Uid| gone.contains(&device);
        self.devices.retain(|d| !gone(d.id));
        self.automation
            .retain(|l| !matches!(l.target, ParamTarget::Device { device, .. } if gone(device)));
        for m in self.devices.iter_mut().flat_map(|d| &mut d.modulators) {
            m.targets.retain(|t| !matches!(t.target, ParamTarget::Device { device, .. } if gone(device)));
        }
    }

    /// Puts `device` in the place of the one of its kind at `old`, in the same chain, on or off as
    /// that was and keyed by what keyed it. It takes over what goes on without the old one: its
    /// modulators that move other devices, and the parallel chains on outputs it has too that it takes.
    /// The rest goes with the old one (see `remove_device`).
    fn replace_device(&mut self, old: Uid, mut device: Device) -> Result<(), String> {
        let index = self.devices.iter().position(|d| d.id == old).ok_or("no such device")?;
        let before = &mut self.devices[index];
        if before.kind != device.kind {
            return Err(format!("{} is no {} device: only another of its kind takes its place", device.name, before.kind.label()));
        }
        if before.branch.is_some() && device.output_capacity() > 0 {
            return Err(format!("{} has outputs of its own, which no device in a parallel chain has", device.name));
        }
        (device.branch, device.stands_in_for) = (before.branch, before.stands_in_for);
        (device.enabled, device.folded) = (before.enabled, before.folded);
        if device.takes_key() && before.takes_key() {
            device.sidechain = before.sidechain;
        }
        let elsewhere = |target: ParamTarget| !matches!(target, ParamTarget::Device { device, .. } if device == old);
        for mut modulator in std::mem::take(&mut before.modulators) {
            modulator.targets.retain(|t| elsewhere(t.target));
            if !modulator.targets.is_empty() {
                device.add_modulator(modulator);
            }
        }
        for output in 0..device.output_capacity() {
            let chain = self.chain(Some(Branch { source: old, output }));
            if chain.iter().all(|i| device.chain_kind().takes(self.devices[*i].kind)) {
                chain.into_iter().for_each(|i| self.devices[i].branch = Some(Branch { source: device.id, output }));
            }
        }
        self.devices.insert(index, device);
        self.remove_device(old);
        Ok(())
    }

    /// Whether automation and modulators can move `target`: not a device's latency, nor what the
    /// track can't send.
    pub fn automatable(&self, target: ParamTarget) -> bool {
        match target {
            ParamTarget::Device { device, param } => self.devices.iter().find(|d| d.id == device).is_none_or(|d| !d.latency_params().contains(&param)),
            ParamTarget::Send(to) => self.send(to).is_some(),
            _ => true,
        }
    }

    /// What a chain takes: the track's own (`None`) every kind, a return's audio effects, a parallel
    /// chain what the device it follows gives its chains.
    pub fn chain_kind(&self, branch: Option<Branch>) -> ChainKind {
        match branch {
            None if self.is_return => ChainKind::Effects,
            None => ChainKind::Track,
            Some(b) => self.devices.iter().find(|d| d.id == b.source).map_or(ChainKind::Effects, Device::chain_kind),
        }
    }

    /// The places in `devices` of a chain, in order: a parallel chain on a device's output, or
    /// the track's own chain (`None`), which a parallel chain's devices are not in.
    pub fn chain(&self, branch: Option<Branch>) -> Vec<usize> {
        self.devices.iter().enumerate().filter(|(_, d)| d.branch == branch).map(|(i, _)| i).collect()
    }

    /// The outputs of the device at `index` to show: those it has, and any it has no more (a band
    /// a Band Split has been set without) that still have a chain, as off.
    pub fn listed_outputs(&self, index: usize) -> Vec<(usize, String, bool)> {
        let device = &self.devices[index];
        let names = device.outputs();
        (0..device.output_capacity())
            .filter_map(|output| {
                let chain = self.chain(Some(Branch { source: device.id, output }));
                match names.get(output) {
                    // A layer by what plays in it.
                    Some(_) if device.is_layer() => {
                        let empty = if device.chain_kind() == ChainKind::Instruments { "Empty" } else { "Dry" };
                        Some((output, chain.first().map_or(empty.into(), |i| self.devices[*i].name.clone()), true))
                    }
                    Some(name) => Some((output, name.clone(), true)),
                    None => (!chain.is_empty()).then(|| (output, device.output_name(output), false)),
                }
            })
            .collect()
    }

    /// Which outputs of the device at `index` are heard in its mix at `beat`: not muted, nor another
    /// soloed, as automation and modulators have it. None for one that mixes none.
    pub fn heard_outputs(&self, index: usize, beat: f64) -> Option<Vec<bool>> {
        let device = &self.devices[index];
        let mix = device.output_mix()?;
        let now = |param: usize| self.live_value(ParamTarget::Device { device: device.id, param }, beat).unwrap_or(device.params[param].value);
        let values: Vec<f32> = device.params.iter().enumerate().map(|(i, p)| p.denormalize(if mix.holds(i) { now(i) } else { p.value })).collect();
        Some((0..mix.most).map(|output| mix.heard(&values, output)).collect())
    }

    /// Where in `devices` a device goes to be `at`th in the chain of `branch` (the end past its last).
    pub fn chain_slot(&self, branch: Option<Branch>, at: usize) -> usize {
        let chain = self.chain(branch);
        match (chain.get(at), chain.last()) {
            (Some(i), _) => *i,
            (None, Some(last)) if branch.is_some() => last + 1,
            _ => self.devices.len(),
        }
    }

    /// Puts a device `at`th in the parallel chain of `branch`, or of the track's chain if `None`.
    pub fn insert_in_chain(&mut self, mut device: Device, branch: Option<Branch>, at: usize) {
        let slot = self.chain_slot(branch, at);
        device.branch = branch;
        self.devices.insert(slot.min(self.devices.len()), device);
    }

    /// Moves the device at `from` to be `at`th in the chain of `branch` (counted with it still there).
    pub fn move_to_chain(&mut self, from: usize, branch: Option<Branch>, at: usize) {
        if from >= self.devices.len() {
            return;
        }
        let slot = self.chain_slot(branch, at);
        let mut device = self.devices.remove(from);
        device.branch = branch;
        let slot = if from < slot { slot - 1 } else { slot };
        let id = device.id;
        self.devices.insert(slot.min(self.devices.len()), device);
        // What stands in for it goes along.
        if let Some(i) = self.devices.iter().position(|d| d.stands_in_for == Some(id)) {
            let stand_in = self.devices.remove(i);
            self.put_after(id, stand_in);
        }
    }

    /// What stands in for `device` where it isn't installed.
    pub fn stand_in(&self, device: Uid) -> Option<&Device> {
        self.devices.iter().find(|d| d.stands_in_for == Some(device))
    }

    /// Has `stand_in` play in place of the plugin `device` where that isn't installed, rather than
    /// what did; None for nothing.
    pub fn set_stand_in(&mut self, device: Uid, stand_in: Option<Device>) {
        if let Some(old) = self.stand_in(device).map(|d| d.id) {
            self.remove_device(old);
        }
        if let Some(stand_in) = stand_in {
            self.put_after(device, Device { stands_in_for: Some(device), ..stand_in });
        }
    }

    /// Has what stands in for `device` take its place in its chain (see `Project::keep_stand_in`).
    fn keep_stand_in(&mut self, device: Uid) {
        if let Some(stand_in) = self.devices.iter_mut().find(|d| d.stands_in_for == Some(device)) {
            stand_in.stands_in_for = None;
            self.remove_device(device);
        }
    }

    fn put_after(&mut self, device: Uid, next: Device) {
        let Some(i) = self.devices.iter().position(|d| d.id == device) else { return };
        let branch = self.devices[i].branch;
        self.devices.insert(i + 1, Device { branch, ..next });
    }
}

/// The next id to give. It says nothing about what is in the project: two with the same in them
/// are the same however far they counted.
#[derive(Clone, Copy, Debug)]
pub struct NextId(u64);

impl NextId {
    pub fn give(&mut self) -> Uid {
        let id = ids::next(self.0);
        self.0 = id + 1;
        Uid(id)
    }
}

impl PartialEq for NextId {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Project {
    next_id: NextId,
    pub tempo: f64,
    pub beats_per_bar: u32,
    pub tracks: Vec<Track>,
    pub master: Track,
    pub loop_range: (f64, f64),
    pub scale: Option<Scale>,
    pub swing: f64,
    pub swing_unit: f64,
    pub sections: Vec<Section>,
    pub settings: Settings,
    /// The clip bank: every clip that has been on the timeline, as it was last (see `bank`).
    pub bank: Vec<Banked>,
    /// The Clip Launcher's slots that hold a clip (see `launcher`).
    pub slots: Vec<Slot>,
    /// How many rows the Clip Launcher has; it shows more where clips are further down.
    pub slot_rows: usize,
}

impl Project {
    pub fn empty() -> Self {
        let mut project = Self {
            next_id: NextId(1),
            tempo: 120.0,
            beats_per_bar: 4,
            tracks: Vec::new(),
            master: Track::new(Uid(0), "Master", Color32::from_gray(180)),
            loop_range: (0.0, 16.0),
            scale: None,
            swing: 0.0,
            swing_unit: SWING_UNIT,
            sections: Vec::new(),
            settings: Settings::default(),
            bank: Vec::new(),
            slots: Vec::new(),
            slot_rows: launcher::MIN_ROWS,
        };
        project.master.id = project.new_id();
        project
    }

    pub fn next_id(&self) -> u64 {
        self.next_id.0
    }

    pub fn reserve_ids(&mut self, next: u64) {
        self.next_id.0 = self.next_id.0.max(next);
    }

    pub fn new_id(&mut self) -> Uid {
        self.next_id.give()
    }

    pub fn add_track(&mut self, name: impl Into<String>) -> Uid {
        let id = self.new_id();
        let color = PALETTE[self.tracks.len() % PALETTE.len()];
        self.tracks.insert(self.first_return(), Track::new(id, name, color));
        self.fit_routing();
        id
    }

    pub fn depth(&self, index: usize) -> usize {
        let mut depth = 0;
        let mut at = self.tracks.get(index).and_then(|t| t.parent);
        while let Some(id) = at {
            depth += 1;
            if depth > self.tracks.len() {
                break;
            }
            at = self.track(id).and_then(|t| t.parent);
        }
        depth
    }

    pub fn is_inside(&self, id: Uid, ancestor: Uid) -> bool {
        let mut at = self.track(id).and_then(|t| t.parent);
        let mut guard = 0;
        while let Some(p) = at {
            if p == ancestor {
                return true;
            }
            guard += 1;
            if guard > self.tracks.len() {
                break;
            }
            at = self.track(p).and_then(|t| t.parent);
        }
        false
    }

    pub fn block_end(&self, index: usize) -> usize {
        let Some(root) = self.tracks.get(index).map(|t| t.id) else { return index };
        let mut end = index + 1;
        while end < self.tracks.len() && self.is_inside(self.tracks[end].id, root) {
            end += 1;
        }
        end
    }

    pub fn hidden(&self, index: usize) -> bool {
        let mut at = self.tracks.get(index).and_then(|t| t.parent);
        let mut guard = 0;
        while let Some(id) = at {
            match self.track(id) {
                Some(t) if t.collapsed => return true,
                Some(t) => at = t.parent,
                None => return false,
            }
            guard += 1;
            if guard > self.tracks.len() {
                break;
            }
        }
        false
    }

    pub fn add_track_in(&mut self, name: impl Into<String>, parent: Option<Uid>) -> Uid {
        let id = self.add_track(name);
        if let Some(group) = parent.filter(|g| self.track(*g).is_some_and(|t| t.group)) {
            self.move_into(id, Some(group));
        }
        id
    }

    /// Adds a track beside `id`, above it or below (a group with all that is in it), in the group it is in.
    pub fn add_track_beside(&mut self, id: Uid, below: bool) -> Option<Uid> {
        let index = self.track_index(id).filter(|i| !self.tracks[*i].is_return)?;
        let parent = self.tracks[index].parent;
        let at = if below { self.block_end(index) } else { index };
        let next = self.tracks.get(at).filter(|t| t.parent == parent && !t.is_return).map(|t| t.id);
        let added = self.add_track(self.next_track_name());
        self.move_tracks(&[added], next, parent);
        Some(added)
    }

    /// Copies tracks (a group with everything inside it) right after their originals, with every clip,
    /// device, plugin state and automation lane. References inside a copied block follow the copy;
    /// references to tracks outside it (a sidechain from the kick, an input, a video input) stay as they were.
    /// Returns the new top-level tracks.
    pub fn duplicate_tracks(&mut self, ids: &[Uid]) -> Vec<Uid> {
        let mut roots: Vec<usize> = ids.iter().filter_map(|id| self.track_index(*id)).collect();
        roots.sort_unstable();
        roots.dedup();
        let blocks: Vec<(usize, usize)> = roots.iter().map(|&i| (i, self.block_end(i))).collect();
        let blocks: Vec<(usize, usize)> = blocks.iter().copied().filter(|&(a, _)| !blocks.iter().any(|&(s, e)| s < a && a < e)).collect();
        let mut created = Vec::new();
        for &(start, end) in blocks.iter().rev() {
            let mut map: HashMap<Uid, Uid> = HashMap::new();
            let mut copy: Vec<Track> = self.tracks[start..end].to_vec();
            for track in &mut copy {
                let id = self.new_id();
                map.insert(track.id, id);
                track.id = id;
                for clip in &mut track.clips {
                    clip.id = self.new_id();
                }
                for device in &mut track.devices {
                    let id = self.new_id();
                    map.insert(device.id, id);
                    device.id = id;
                }
                for clip in &mut track.clips {
                    if let ClipContent::Midi(m) = &mut clip.content {
                        for layer in &mut m.layers {
                            layer.id = self.new_id();
                        }
                    }
                }
            }
            let follow = |id: Uid| map.get(&id).copied().unwrap_or(id);
            for track in &mut copy {
                track.parent = track.parent.map(follow);
                track.sends.iter_mut().for_each(|s| s.to = follow(s.to));
                track.sources_follow(follow);
                for device in &mut track.devices {
                    device.branch = device.branch.map(|b| Branch { source: follow(b.source), ..b });
                    device.stands_in_for = device.stands_in_for.map(follow);
                    for input in &mut device.inputs {
                        input.source = input.source.map(follow);
                    }
                }
                let retarget = |target: &mut ParamTarget| {
                    match target {
                        ParamTarget::Device { device, .. } => *device = follow(*device),
                        ParamTarget::Send(to) => *to = follow(*to),
                        ParamTarget::Volume | ParamTarget::Pan => {}
                    }
                };
                for lane in &mut track.automation {
                    retarget(&mut lane.target);
                }
                for m in track.devices.iter_mut().flat_map(|d| &mut d.modulators) {
                    m.targets.iter_mut().for_each(|t| retarget(&mut t.target));
                }
            }
            copy[0].name = numbered(&copy[0].name);
            created.push(copy[0].id);
            self.tracks.splice(end..end, copy);
        }
        self.fit_routing();
        created.reverse();
        created
    }

    pub fn add_group(&mut self, name: impl Into<String>, parent: Option<Uid>) -> Uid {
        let id = self.add_track(name);
        if let Some(t) = self.track_mut(id) {
            t.group = true;
            t.parent = parent;
            t.height = 44.0;
        }
        id
    }

    fn take_block(&mut self, index: usize) -> Vec<Track> {
        let end = self.block_end(index);
        self.tracks.drain(index..end).collect()
    }

    pub fn group_tracks(&mut self, ids: &[Uid]) -> Option<Uid> {
        let mut roots: Vec<usize> = ids.iter().filter_map(|id| self.track_index(*id)).collect();
        roots.sort_unstable();
        roots.dedup();
        let roots: Vec<Uid> = roots
            .iter()
            .map(|i| self.tracks[*i].id)
            .filter(|id| !ids.iter().any(|other| other != id && self.is_inside(*id, *other)))
            .filter(|id| self.track(*id).is_some_and(|t| !t.is_return))
            .collect();
        let first = *roots.first()?;
        let parent = self.track(first)?.parent;
        let count = self.tracks.iter().filter(|t| t.group).count();
        let group = self.add_group(format!("Group {}", count + 1), parent);
        let group_track = self.tracks.remove(self.track_index(group)?);
        let at = self.track_index(first)?;
        let mut blocks = Vec::new();
        for id in &roots {
            let index = self.track_index(*id)?;
            let mut block = self.take_block(index);
            block[0].parent = Some(group);
            blocks.extend(block);
        }
        let at = at.min(self.tracks.len());
        self.tracks.insert(at, group_track);
        for (k, t) in blocks.into_iter().enumerate() {
            self.tracks.insert(at + 1 + k, t);
        }
        Some(group)
    }

    pub fn move_tracks(&mut self, ids: &[Uid], before: Option<Uid>, parent: Option<Uid>) -> bool {
        // Returns keep to themselves, after the tracks: they move along with other returns only.
        let Some(returns) = self.tracks.iter().find(|t| ids.contains(&t.id)).map(|t| t.is_return) else { return false };
        let same = |id: Uid| self.track(id).is_some_and(|t| t.is_return == returns);
        let roots: Vec<Uid> = self.tracks.iter().map(|t| t.id).filter(|id| ids.contains(id) && same(*id) && !ids.iter().any(|o| o != id && self.is_inside(*id, *o))).collect();
        if returns && (parent.is_some() || before.is_some_and(|b| !same(b))) {
            return false;
        }
        let before = before.filter(|b| same(*b));
        let blocked = |t: Uid| roots.iter().any(|r| *r == t || self.is_inside(t, *r));
        if parent.is_some_and(|p| blocked(p) || !self.track(p).is_some_and(|t| t.group)) || before.is_some_and(blocked) {
            return false;
        }
        let mut moved = Vec::new();
        for root in &roots {
            let Some(index) = self.track_index(*root) else { continue };
            let mut block = self.take_block(index);
            block[0].parent = parent;
            moved.extend(block);
        }
        let at = match (before.and_then(|b| self.track_index(b)), parent.and_then(|p| self.track_index(p))) {
            (Some(i), _) => i,
            (None, Some(p)) => self.block_end(p),
            (None, None) if returns => self.tracks.len(),
            (None, None) => self.first_return(),
        };
        for (k, t) in moved.into_iter().enumerate() {
            self.tracks.insert(at + k, t);
        }
        self.fit_routing();
        true
    }

    /// Puts right what can be at odds once several people have changed the project at the same time,
    /// though each change was fine where it was made: a track in a group that is gone, or away from
    /// it in the list, a device on an output of one that is gone, the same thing in two places.
    pub fn tidy(&mut self) {
        let mut seen = std::collections::HashSet::from([self.master.id]);
        self.tracks.retain(|t| seen.insert(t.id));
        for track in self.tracks.iter_mut().chain(std::iter::once(&mut self.master)) {
            track.clips.retain(|c| seen.insert(c.id));
            track.devices.retain(|d| seen.insert(d.id));
            let lost = |devices: &[Device]| {
                let there = |id: Uid| devices.iter().any(|d| d.id == id);
                devices.iter().position(|d| d.branch.map(|b| b.source).into_iter().chain(d.stands_in_for).any(|on| on == d.id || !there(on)))
            };
            while let Some(i) = lost(&track.devices) {
                track.devices.remove(i);
            }
        }
        let groups: std::collections::HashSet<Uid> = self.tracks.iter().filter(|t| t.group).map(|t| t.id).collect();
        for t in &mut self.tracks {
            t.parent = t.parent.filter(|p| groups.contains(p) && !t.is_return);
        }
        for i in 0..self.tracks.len() {
            if self.is_inside(self.tracks[i].id, self.tracks[i].id) {
                self.tracks[i].parent = None;
            }
        }
        // Each group with all that is in it right after it, as they come, and the returns at the end.
        let mut inside: HashMap<Option<Uid>, Vec<usize>> = HashMap::new();
        for (i, t) in self.tracks.iter().enumerate().rev() {
            inside.entry(t.parent).or_default().push(i);
        }
        let mut next = inside.remove(&None).unwrap_or_default();
        let mut order = Vec::with_capacity(self.tracks.len());
        while let Some(i) = next.pop() {
            order.push(i);
            next.extend(inside.remove(&Some(self.tracks[i].id)).unwrap_or_default());
        }
        order.sort_by_key(|i| self.tracks[*i].is_return);
        if !order.is_sorted() {
            let mut tracks: Vec<Option<Track>> = std::mem::take(&mut self.tracks).into_iter().map(Some).collect();
            self.tracks = order.into_iter().filter_map(|i| tracks[i].take()).collect();
        }
        self.sections.sort_by(|a, b| a.start.total_cmp(&b.start));
        self.sections.dedup_by(|b, a| a.start == b.start);
        self.fit_routing();
    }

    /// Sees to it that each stand-in plays only where what it stands in for is on and isn't
    /// `installed`. Says whether that changed anything.
    pub fn spare_stand_ins(&mut self, installed: impl Fn(&PluginRef) -> bool) -> bool {
        let mut changed = false;
        for track in self.tracks.iter_mut().chain(std::iter::once(&mut self.master)) {
            for i in 0..track.devices.len() {
                let Some(original) = track.devices[i].stands_in_for else { continue };
                let needed = track.devices.iter().find(|d| d.id == original).is_none_or(|d| d.enabled && d.plugin.as_ref().is_some_and(|p| !installed(p)));
                changed |= track.devices[i].set_spare(!needed);
            }
        }
        changed
    }

    pub fn ungroup(&mut self, group: Uid) {
        let Some(index) = self.track_index(group).filter(|i| self.tracks[*i].group) else { return };
        let parent = self.tracks[index].parent;
        for t in &mut self.tracks {
            if t.parent == Some(group) {
                t.parent = parent;
            }
        }
        self.tracks.remove(index);
    }

    pub fn move_into(&mut self, id: Uid, group: Option<Uid>) -> bool {
        if let Some(g) = group
            && (g == id || self.is_inside(g, id) || !self.track(g).is_some_and(|t| t.group))
        {
            return false;
        }
        let Some(index) = self.track_index(id).filter(|i| !self.tracks[*i].is_return) else { return false };
        let mut block = self.take_block(index);
        block[0].parent = group;
        let at = match group.and_then(|g| self.track_index(g)) {
            Some(gi) => self.block_end(gi),
            None => self.first_return(),
        };
        for (k, t) in block.into_iter().enumerate() {
            self.tracks.insert(at + k, t);
        }
        true
    }

    pub fn remove_track(&mut self, id: Uid) {
        if let Some(index) = self.track_index(id) {
            self.take_block(index);
            // Its slots in the launcher go with it.
            let tracks: std::collections::HashSet<Uid> = self.tracks.iter().map(|t| t.id).collect();
            self.slots.retain(|s| tracks.contains(&s.track));
            // And with a return what was sent to it.
            self.fit_routing();
        }
    }

    pub fn shift_track(&mut self, id: Uid, up: bool) -> bool {
        let Some(index) = self.track_index(id) else { return false };
        let (parent, returns) = (self.tracks[index].parent, self.tracks[index].is_return);
        let end = self.block_end(index);
        let sibling = if up {
            (0..index).rev().find(|i| self.tracks[*i].parent == parent && self.block_end(*i) == index)
        } else {
            (end < self.tracks.len() && self.tracks[end].parent == parent).then_some(end)
        };
        let Some(other) = sibling.filter(|i| self.tracks[*i].is_return == returns) else { return false };
        let (a, b) = if up { (other, index) } else { (index, other) };
        let b_end = self.block_end(b);
        self.tracks[a..b_end].rotate_left(b - a);
        self.fit_routing();
        true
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

    /// Every track there is, the master last: what has devices.
    pub fn with_master(&self) -> impl Iterator<Item = &Track> {
        self.tracks.iter().chain(std::iter::once(&self.master))
    }

    pub fn with_master_mut(&mut self) -> impl Iterator<Item = &mut Track> {
        self.tracks.iter_mut().chain(std::iter::once(&mut self.master))
    }

    /// The track, or the master, that has `device`.
    pub fn track_of_device(&self, device: Uid) -> Option<&Track> {
        self.with_master().find(|t| t.devices.iter().any(|d| d.id == device))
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

    /// The clip `id`, on the timeline or in a slot of the Clip Launcher.
    pub fn clip(&self, id: Uid) -> Option<&Clip> {
        self.locate_clip(id).map(|(t, c)| &self.tracks[t].clips[c]).or_else(|| self.slot_of(id).map(|s| &s.clip))
    }

    pub fn clip_mut(&mut self, id: Uid) -> Option<&mut Clip> {
        self.clip_and_ids(id).map(|(clip, _)| clip)
    }

    /// The clip `id`, with what gives new ids for what is put in it.
    fn clip_and_ids(&mut self, id: Uid) -> Option<(&mut Clip, &mut NextId)> {
        let clip = match self.locate_clip(id) {
            Some((t, c)) => &mut self.tracks[t].clips[c],
            None => &mut self.slots.iter_mut().find(|s| s.clip.id == id)?.clip,
        };
        Some((clip, &mut self.next_id))
    }

    /// The track clip `id` is on, or whose column of the launcher it is in.
    pub fn clip_track(&self, id: Uid) -> Option<&Track> {
        self.locate_clip(id).map(|(t, _)| &self.tracks[t]).or_else(|| self.slot_of(id).and_then(|s| self.track(s.track)))
    }

    pub fn move_clip_to_track(&mut self, id: Uid, track: usize) {
        if let Some((from, ci)) = self.locate_clip(id)
            && from != track
            && self.tracks.get(track).is_some_and(Track::takes_clips)
        {
            let clip = self.tracks[from].clips.remove(ci);
            self.tracks[track].clips.push(clip);
        }
    }

    pub fn remove_clips(&mut self, ids: &[Uid]) {
        for track in &mut self.tracks {
            track.clips.retain(|c| !ids.contains(&c.id));
        }
        self.slots.retain(|s| !ids.contains(&s.clip.id));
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
        self.tracks[t].clips[c].fade_out = 0.0;
        self.tracks[t].clips.insert(c + 1, right);
        Some(new)
    }

    pub fn settle(&mut self, winners: &[Uid]) {
        for &id in winners {
            let Some((t, c)) = self.locate_clip(id) else { continue };
            let (s, e) = (self.tracks[t].clips[c].start, self.tracks[t].clips[c].end());
            let losers: Vec<Uid> = self.tracks[t]
                .clips
                .iter()
                .filter(|o| !winners.contains(&o.id) && o.start < e - 1e-9 && o.end() > s + 1e-9)
                .map(|o| o.id)
                .collect();
            for other in losers {
                let Some(o) = self.clip(other).cloned() else { continue };
                let (before, after) = (o.start < s - 1e-9, o.end() > e + 1e-9);
                match (before, after) {
                    (false, false) => self.remove_clips(&[other]),
                    (true, false) => {
                        if let Some(c) = self.clip_mut(other) {
                            c.length = s - c.start;
                        }
                    }
                    (false, true) => {
                        if let (Some(kept), Some(c)) = (o.trimmed(e, o.end()), self.clip_mut(other)) {
                            *c = kept;
                        }
                    }
                    (true, true) => {
                        self.split_clip(other, e);
                        if let Some(c) = self.clip_mut(other) {
                            c.length = s - c.start;
                        }
                    }
                }
            }
        }
    }

    pub fn placement(&self) -> std::collections::HashMap<Uid, (usize, f64, f64)> {
        self.tracks
            .iter()
            .enumerate()
            .flat_map(|(t, track)| track.clips.iter().map(move |c| (c.id, (t, c.start, c.end()))))
            .collect()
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
            self.delete_from_clip(id, start, end);
        }
    }

    /// Takes the time from `start` to `end` out of clip `id`: what is left before it stays the clip,
    /// or else what is left after it, so an editor with it open keeps showing it. A launcher's slot
    /// holds one clip, so there the other part goes.
    pub fn delete_from_clip(&mut self, id: Uid, start: f64, end: f64) {
        let Some(clip) = self.clip(id).filter(|c| c.start < end && c.end() > start) else { return };
        if self.slot_of(id).is_some() {
            let parts = [(clip.start, start), (end, clip.end())];
            let rest = parts.into_iter().filter(|(a, b)| b - a > 1e-9).find_map(|(a, b)| clip.trimmed(a, b));
            match (rest, self.clip_mut(id)) {
                (Some(rest), Some(clip)) => *clip = Clip { start: 0.0, ..rest },
                _ => self.remove_clips(&[id]),
            }
            return;
        }
        if clip.start < start - 1e-9 {
            self.split_clip(id, end);
            if let Some(gone) = self.split_clip(id, start) {
                self.remove_clips(&[gone]);
            }
        } else if let Some(rest) = (clip.end() > end + 1e-9).then(|| clip.trimmed(end, clip.end())).flatten() {
            if let Some(clip) = self.clip_mut(id) {
                *clip = rest;
            }
        } else {
            self.remove_clips(&[id]);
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

    /// Links the identical clips among `ids` (each set of identical clips becomes its own link) and
    /// returns how many clips got linked. Linked clips take the name and colour of the first one.
    pub fn link_clips(&mut self, ids: &[Uid]) -> usize {
        let clips: Vec<Clip> = ids.iter().filter_map(|id| self.clip(*id).cloned()).collect();
        let mut groups: Vec<Vec<&Clip>> = Vec::new();
        for clip in &clips {
            match groups.iter_mut().find(|g| g[0].identical(clip)) {
                Some(group) => group.push(clip),
                None => groups.push(vec![clip]),
            }
        }
        let mut linked = 0;
        for group in groups.into_iter().filter(|g| g.len() > 1) {
            let link = group.iter().find_map(|c| c.link).unwrap_or_else(|| self.new_id());
            let shared = group[0].shared();
            for clip in &group {
                if let Some(c) = self.clip_mut(clip.id) {
                    c.link = Some(link);
                    c.set_shared(&shared);
                    linked += 1;
                }
            }
        }
        linked
    }

    pub fn unlink_clips(&mut self, ids: &[Uid]) -> usize {
        let mut count = 0;
        for id in ids {
            if let Some(c) = self.clip_mut(*id)
                && c.link.take().is_some()
            {
                count += 1;
            }
        }
        count
    }

    /// Keeps linked clones identical: a clone whose shared part changed since `before` (last frame's
    /// state) passes the change to the others. Returns the new state to compare against next time.
    pub fn sync_links(&mut self, before: &HashMap<Uid, Shared>) -> HashMap<Uid, Shared> {
        let mut groups: HashMap<Uid, Vec<Uid>> = HashMap::new();
        for clip in self.tracks.iter().flat_map(|t| &t.clips) {
            if let Some(link) = clip.link {
                groups.entry(link).or_default().push(clip.id);
            }
        }
        let mut now = HashMap::new();
        for members in groups.values() {
            let source = members.iter().filter_map(|id| self.clip(*id)).find(|c| before.get(&c.id).is_some_and(|b| *b != c.shared())).map(Clip::shared);
            if let Some(shared) = &source {
                for id in members {
                    if let Some(c) = self.clip_mut(*id)
                        && c.shared() != *shared
                    {
                        c.set_shared(shared);
                    }
                }
            }
            for id in members {
                if let Some(c) = self.clip(*id) {
                    now.insert(*id, c.shared());
                }
            }
        }
        now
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
            media.set_path(path.to_path_buf());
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

    pub fn meters(&self) -> Vec<Section> {
        let mut out = vec![Section { start: 0.0, beats_per_bar: self.beats_per_bar, swing: self.swing, swing_unit: self.swing_unit, scale: self.scale }];
        out.extend(self.sections.iter().filter(|s| s.start > 0.0).copied());
        out.sort_by(|a, b| a.start.total_cmp(&b.start));
        out
    }

    /// The notes of the scale where clip `clip` plays `content` of its content, a bit for each of the
    /// twelve; all of them where the song has none.
    pub fn scale_in(&self, clip: Uid, content: f64) -> u16 {
        let at = self.clip(clip).map_or(0.0, |c| c.project_beat(content, c.start));
        self.meter_at(at).scale.map_or(0xfff, |s| s.mask())
    }

    pub fn meter_at(&self, beat: f64) -> Section {
        let meters = self.meters();
        let i = meters.partition_point(|s| s.start <= beat + 1e-9);
        meters[i.saturating_sub(1)]
    }

    pub fn set_meter_at(&mut self, beat: f64, meter: Section) {
        let start = self.meter_at(beat).start;
        match self.sections.iter_mut().find(|s| s.start == start && start > 0.0) {
            Some(s) => *s = Section { start, ..meter },
            None => {
                self.beats_per_bar = meter.beats_per_bar;
                self.swing = meter.swing;
                self.swing_unit = meter.swing_unit;
                self.scale = meter.scale;
            }
        }
    }

    pub fn bars(&self) -> Bars {
        Bars::new(&self.meters())
    }

    /// The song's swing, which everything on the grid plays through.
    pub fn swing(&self) -> Swing {
        Swing::new(&self.meters())
    }

    /// The beat as `clip` has it written that is heard at `beat`: through the swing when the clip is
    /// on the grid, the beat itself when it plays as recorded.
    pub fn written_beat(&self, clip: &Clip, beat: f64) -> f64 {
        if clip.on_grid() { self.swing().written(beat) } else { beat }
    }

    /// Where the beat `clip` has written at `beat` is heard: the way back from `written_beat`.
    pub fn heard_beat(&self, clip: &Clip, beat: f64) -> f64 {
        if clip.on_grid() { self.swing().heard(beat) } else { beat }
    }

    pub fn add_section(&mut self, beat: f64) -> Option<f64> {
        let start = self.bars().snap_to_bar(beat);
        if start <= 0.0 || self.sections.iter().any(|s| (s.start - start).abs() < 1e-6) {
            return None;
        }
        let meter = self.meter_at(start);
        self.sections.push(Section { start, ..meter });
        self.sections.sort_by(|a, b| a.start.total_cmp(&b.start));
        Some(start)
    }

    pub fn move_section(&mut self, from: f64, to: f64) -> f64 {
        let Some(index) = self.sections.iter().position(|s| s.start == from) else { return from };
        let others: Vec<f64> = self.sections.iter().map(|s| s.start).filter(|s| *s != from).collect();
        if to <= 0.0 || others.iter().any(|s| (s - to).abs() < 1e-6) {
            return from;
        }
        self.sections[index].start = to;
        self.sections.sort_by(|a, b| a.start.total_cmp(&b.start));
        to
    }

    pub fn remove_section(&mut self, start: f64) {
        self.sections.retain(|s| s.start != start);
    }

    /// How long one of the song's beats lasts, in seconds.
    pub fn seconds_per_beat(&self) -> f64 {
        seconds_per_beat(self.tempo)
    }

    /// How many beats a bar of the song's first section has, which loops are fitted to.
    pub fn bar(&self) -> f64 {
        self.beats_per_bar as f64
    }

    pub fn beats_to_seconds(&self, beats: f64) -> f64 {
        beats_to_seconds(beats, self.tempo)
    }

    pub fn seconds_to_beats(&self, seconds: f64) -> f64 {
        seconds_to_beats(seconds, self.tempo)
    }

    /// A song with something of everything, for tests to work on. What mms opens with is `crate::demo`.
    #[cfg(test)]
    pub fn demo() -> Self {
        use AutomationShape::{Curve, Hold, Saw, Sine, Triangle};

        fn clip(p: &mut Project, kind: ClipKind, name: &str, start: f64, length: f64, period: f64, notes: &[Note]) -> Clip {
            let mut clip = p.new_clip(kind, start, length);
            clip.name = name.into();
            if let ClipContent::Midi(m) = &mut clip.content {
                for note in notes {
                    m.add(note.clone());
                }
            }
            if period < length {
                clip.loop_region = Some((0.0, period));
            }
            clip
        }
        fn device(p: &mut Project, track: Uid, name: &str, values: &[(usize, f32)]) -> Uid {
            let id = p.new_id();
            let mut device = Device::create(name, id).unwrap();
            for (index, value) in values {
                device.params[*index].value = device.params[*index].normalize(*value);
            }
            p.track_mut(track).unwrap().devices.push(device);
            id
        }
        /// A Drum Synth playing one of its built-in presets, then `values` over it.
        fn drum(p: &mut Project, track: Uid, preset: &str, values: &[(usize, f32)]) -> Uid {
            let id = device(p, track, "Drum Synth", &[]);
            let found = crate::presets::built_in("Drum Synth").into_iter().find(|x| x.name == preset).unwrap();
            let synth = p.track_mut(track).unwrap().devices.iter_mut().find(|d| d.id == id).unwrap();
            found.apply(synth);
            for (index, value) in values {
                synth.params[*index].value = synth.params[*index].normalize(*value);
            }
            id
        }
        fn automate(p: &mut Project, track: Uid, target: ParamTarget, points: &[(f64, f32, AutomationShape, f32)]) {
            let t = p.track_mut(track).unwrap();
            let lane = t.ensure_lane(target);
            t.automation[lane].points = points.iter().map(|&(beat, value, shape, tension)| AutomationPoint { shape, tension, ..AutomationPoint::new(beat, value) }).collect();
        }
        fn mix(p: &mut Project, track: Uid, color: usize, volume: f32, pan: f32) {
            let t = p.track_mut(track).unwrap();
            t.color = PALETTE[color];
            t.volume.value = t.volume.normalize(volume);
            t.pan.value = t.pan.normalize(pan);
        }
        fn repeat(notes: &[Note], period: f64, times: usize) -> Vec<Note> {
            (0..times).flat_map(|k| notes.iter().map(move |n| Note::new(n.pitch, n.start + k as f64 * period, n.length, n.velocity))).collect()
        }

        let mut p = Self::empty();
        p.tempo = 124.0;
        p.scale = Some(Scale { root: 0, kind: ScaleKind::Minor });
        p.loop_range = (128.0, 160.0);
        p.sections = [(32.0, 0.2), (96.0, 0.0), (128.0, 0.2), (192.0, 0.0)]
            .into_iter()
            .map(|(start, swing)| Section { start, beats_per_bar: 4, swing, swing_unit: SWING_UNIT, scale: p.scale })
            .collect();

        let chords: [[u8; 3]; 4] = [[60, 63, 67], [58, 62, 65], [56, 60, 63], [55, 58, 62]];
        let roots: [u8; 4] = [36, 34, 32, 31];

        let drums = p.add_group("Drums", None);
        let kick = p.add_track_in("Kick", Some(drums));
        let clap = p.add_track_in("Clap", Some(drums));
        let hats = p.add_track_in("Hats", Some(drums));
        let perc = p.add_track_in("Perc", Some(drums));
        let crash = p.add_track_in("Crash", Some(drums));
        let synths = p.add_group("Synths", None);
        let bass = p.add_track_in("Bass", Some(synths));
        let keys = p.add_track_in("Chords", Some(synths));
        let pad = p.add_track_in("Pad", Some(synths));
        let lead = p.add_track_in("Lead", Some(synths));
        let vox = p.add_track("Vocals");
        let fx = p.add_track("FX");
        let visuals = p.add_track("Visuals");
        for (track, color, volume, pan) in [
            (drums, 0, 0.0, 0.0),
            (kick, 0, 0.0, 0.0),
            (clap, 1, -5.0, 0.0),
            (hats, 2, -11.0, 18.0),
            (perc, 3, -12.0, -22.0),
            (crash, 3, -16.0, 24.0),
            (synths, 6, -2.0, 0.0),
            (bass, 5, -4.0, 0.0),
            (keys, 6, -9.0, 0.0),
            (pad, 4, -8.0, 0.0),
            (lead, 7, -10.0, 0.0),
            (vox, 8, -4.0, 0.0),
            (fx, 2, -10.0, 0.0),
            (visuals, 9, -11.0, 0.0),
        ] {
            mix(&mut p, track, color, volume, pan);
        }
        device(&mut p, drums, "Compressor", &[(0, -14.0), (1, 3.0), (4, 2.0)]);
        device(&mut p, synths, "EQ", &[(eq::band(0, eq::GAIN), -2.0), (eq::band(2, eq::GAIN), 1.5)]);
        let pump = device(&mut p, synths, "Ducker", &[(duck::AMOUNT, 45.0), (duck::LENGTH, 210.0), (duck::THRESHOLD, -24.0)]);
        if let Some(d) = p.track_mut(synths).and_then(|t| t.devices.iter_mut().find(|d| d.id == pump)) {
            d.sidechain = Some(AudioSource::Track(kick));
        }
        let master = p.master.id;
        device(&mut p, master, "Compressor", &[(0, -8.0), (1, 2.0), (2, 20.0)]);

        let four: Vec<Note> = (0..4).map(|b| Note::new(36, b as f64, 0.25, 0.95)).collect();
        let mut push: Vec<Note> = (0..16).map(|b| Note::new(36, b as f64, 0.25, 0.95)).collect();
        push.push(Note::new(36, 15.5, 0.25, 0.6));
        device(&mut p, kick, "Kick Synth", &[(kick::PITCH, 47.0), (kick::SWEEP, 30.0), (kick::SWEEP_TIME, 40.0), (kick::HOLD, 50.0), (kick::DECAY, 320.0), (kick::CURVE, 35.0), (kick::CLICK_TYPE, 0.0), (kick::CLICK_LEVEL, 55.0), (kick::CLICK_DECAY, 9.0), (kick::CLICK_TONE, 3200.0), (kick::DRIVE, 30.0), (kick::OUTPUT, -3.0)]);
        let parts = [
            clip(&mut p, ClipKind::Midi, "Kick", 0.0, 32.0, 4.0, &four),
            clip(&mut p, ClipKind::Midi, "Kick Push", 32.0, 64.0, 16.0, &push),
            clip(&mut p, ClipKind::Midi, "Kick Push", 128.0, 64.0, 16.0, &push),
            clip(&mut p, ClipKind::Midi, "Kick", 192.0, 16.0, 4.0, &four),
        ];
        p.track_mut(kick).unwrap().clips.extend(parts);

        let backbeat = [Note::new(39, 1.0, 0.25, 0.85), Note::new(39, 3.0, 0.25, 0.85), Note::new(39, 5.0, 0.25, 0.85), Note::new(39, 7.0, 0.25, 0.9), Note::new(38, 7.75, 0.2, 0.35)];
        let roll: Vec<Note> = (0..4)
            .map(|i| i as f64 * 0.5)
            .chain((0..12).map(|i| 2.0 + i as f64 * 0.25))
            .chain((0..8).map(|i| 5.0 + i as f64 * 0.125))
            .chain((0..16).map(|i| 6.0 + i as f64 * 0.125))
            .map(|t| Note::new(38, t, 0.1, 0.3 + 0.7 * (t / 8.0) as f32))
            .collect();
        drum(&mut p, clap, "Clap", &[]);
        device(&mut p, clap, "Reverb", &[(0, 35.0), (1, 1.2), (3, 18.0)]);
        let parts = [
            clip(&mut p, ClipKind::Midi, "Backbeat", 32.0, 64.0, 8.0, &backbeat),
            clip(&mut p, ClipKind::Midi, "Snare Roll", 120.0, 8.0, 8.0, &roll),
            clip(&mut p, ClipKind::Midi, "Backbeat", 128.0, 64.0, 8.0, &backbeat),
        ];
        p.track_mut(clap).unwrap().clips.extend(parts);

        let offbeat: Vec<Note> = (0..4).map(|b| Note::new(42, b as f64 + 0.5, 0.1, 0.6)).collect();
        let accents = [0.45, 0.25, 0.75, 0.3];
        let sixteenths: Vec<Note> = (0..16).map(|i| Note::new(42, i as f64 * 0.25, 0.1, accents[i % 4])).collect();
        // The hats are gated: a long note rings open, until the next hit chokes it.
        let opens: Vec<Note> = (0..16).map(|i| if i % 4 == 2 { Note::new(46, i as f64 * 0.25, 0.5, 0.65) } else { Note::new(42, i as f64 * 0.25, 0.1, accents[i % 4]) }).collect();
        device(&mut p, hats, "Quantize", &[(1, 100.0)]);
        drum(&mut p, hats, "Hi-Hat", &[]);
        let parts = [
            clip(&mut p, ClipKind::Midi, "Offbeat Hats", 0.0, 32.0, 4.0, &offbeat),
            clip(&mut p, ClipKind::Midi, "Shuffle Hats", 32.0, 64.0, 4.0, &sixteenths),
            clip(&mut p, ClipKind::Midi, "Offbeat Hats", 112.0, 16.0, 4.0, &offbeat),
            clip(&mut p, ClipKind::Midi, "Open Hats", 128.0, 64.0, 4.0, &opens),
            clip(&mut p, ClipKind::Midi, "Offbeat Hats", 192.0, 24.0, 4.0, &offbeat),
        ];
        p.track_mut(hats).unwrap().clips.extend(parts);
        automate(&mut p, hats, ParamTarget::Volume, &[(0.0, 0.66, Curve, 0.0), (32.0, 0.76, Curve, 0.4), (192.0, 0.76, Curve, 0.0), (216.0, 0.6, Curve, -0.3)]);

        // Toms following the keys, an octave up so these notes land between floor and high toms.
        let groove = [(0.75, 47u8, 0.6), (1.5, 55, 0.35), (2.25, 45, 0.55), (3.5, 50, 0.6), (4.75, 47, 0.5), (5.5, 55, 0.35), (6.5, 43, 0.6), (7.25, 45, 0.5)];
        let groove: Vec<Note> = groove.iter().map(|&(t, pitch, v)| Note::new(pitch, t, 0.2, v)).collect();
        let phrase = repeat(&groove, 8.0, 4);
        drum(&mut p, perc, "Tom", &[(drum::TUNE, 12.0)]);
        device(&mut p, perc, "Delay", &[(1, 30.0), (2, 18.0)]);
        let parts = [
            clip(&mut p, ClipKind::Midi, "Perc", 32.0, 64.0, 32.0, &phrase),
            clip(&mut p, ClipKind::Midi, "Perc", 128.0, 64.0, 32.0, &phrase),
        ];
        p.track_mut(perc).unwrap().clips.extend(parts);
        automate(&mut p, perc, ParamTarget::Pan, &[(32.0, 0.3, Curve, 0.0), (96.0, 0.7, Triangle, 0.25), (128.0, 0.3, Curve, 0.0), (192.0, 0.7, Triangle, 0.25)]);

        let hit = [Note::new(49, 0.0, 1.0, 0.8)];
        drum(&mut p, crash, "Cymbal", &[]);
        let parts = [
            clip(&mut p, ClipKind::Midi, "Crash", 32.0, 64.0, 32.0, &hit),
            clip(&mut p, ClipKind::Midi, "Crash", 128.0, 64.0, 32.0, &hit),
            clip(&mut p, ClipKind::Midi, "Crash", 192.0, 4.0, 4.0, &hit),
        ];
        p.track_mut(crash).unwrap().clips.extend(parts);

        let mut line = Vec::new();
        let mut sub = Vec::new();
        for (bar, root) in roots.iter().enumerate() {
            let at = bar as f64 * 4.0;
            for b in 0..4 {
                let beat = at + b as f64;
                line.push(Note::new(*root, beat + 0.5, 0.35, 0.85));
                if b % 2 == 1 {
                    line.push(Note::new(root + 12, beat + 0.75, 0.2, 0.5));
                }
            }
            sub.push(Note::new(*root, at, 3.9, 0.6));
        }
        let bass_synth = device(&mut p, bass, "Polysynth", &[(poly::RESONANCE, 30.0), (poly::ATTACK, 2.0), (poly::DECAY, 260.0), (poly::SUSTAIN, 70.0), (poly::RELEASE, 120.0), (poly::FILTER_ENV, 35.0), (poly::F_DECAY, 220.0), (poly::osc(1, poly::ON), 1.0), (poly::osc(1, poly::OCTAVE), -1.0), (poly::osc(1, poly::LEVEL), 55.0)]);
        device(&mut p, bass, "Compressor", &[(0, -18.0), (1, 4.0), (4, 3.0)]);
        let parts = [
            clip(&mut p, ClipKind::Midi, "Bassline", 32.0, 64.0, 16.0, &line),
            clip(&mut p, ClipKind::Midi, "Sub Swell", 112.0, 16.0, 16.0, &sub),
            clip(&mut p, ClipKind::Midi, "Bassline", 128.0, 64.0, 16.0, &line),
            clip(&mut p, ClipKind::Midi, "Bassline", 192.0, 16.0, 16.0, &line),
        ];
        p.track_mut(bass).unwrap().clips.extend(parts);
        automate(
            &mut p,
            bass,
            ParamTarget::Device { device: bass_synth, param: 1 },
            &[(32.0, 0.42, Curve, 0.0), (96.0, 0.56, Curve, 0.3), (112.0, 0.3, Curve, 0.0), (128.0, 0.6, Curve, 0.5), (160.0, 0.6, Curve, 0.0), (192.0, 0.78, Sine, 0.25), (208.0, 0.38, Curve, -0.4)],
        );
        p.track_mut(bass).unwrap().automation_open = true;

        let sustained: Vec<Note> = chords.iter().enumerate().flat_map(|(i, c)| c.iter().map(move |&pitch| Note::new(pitch, i as f64 * 4.0, 3.9, 0.55))).collect();
        let stabs: Vec<Note> = chords
            .iter()
            .enumerate()
            .flat_map(|(i, c)| [(0.0, 1.25), (1.5, 1.25), (3.0, 0.75)].into_iter().flat_map(move |(t, len)| c.iter().map(move |&pitch| Note::new(pitch, i as f64 * 4.0 + t, len, 0.7))))
            .collect();
        let chord_synth = device(&mut p, keys, "Polysynth", &[(poly::RESONANCE, 15.0), (poly::ATTACK, 40.0), (poly::RELEASE, 600.0), (poly::osc(0, poly::UNISON), 3.0), (poly::osc(0, poly::DETUNE), 18.0), (poly::osc(1, poly::ON), 1.0), (poly::osc(1, poly::MODE), 1.0), (poly::osc(1, poly::TABLE), 2.0), (poly::osc(1, poly::POSITION), 40.0), (poly::osc(1, poly::LEVEL), 45.0)]);
        let chord_verb = device(&mut p, keys, "Reverb", &[(0, 70.0), (1, 3.5), (3, 22.0)]);
        let parts = [
            clip(&mut p, ClipKind::Midi, "Chords", 0.0, 32.0, 16.0, &sustained),
            clip(&mut p, ClipKind::Midi, "Chords", 32.0, 64.0, 16.0, &sustained),
            clip(&mut p, ClipKind::Midi, "Chords", 96.0, 32.0, 16.0, &sustained),
            clip(&mut p, ClipKind::Midi, "Stabs", 128.0, 64.0, 16.0, &stabs),
            clip(&mut p, ClipKind::Midi, "Chords", 192.0, 32.0, 16.0, &sustained),
        ];
        p.track_mut(keys).unwrap().clips.extend(parts);
        automate(
            &mut p,
            keys,
            ParamTarget::Device { device: chord_synth, param: 1 },
            &[(0.0, 0.35, Curve, 0.0), (32.0, 0.66, Curve, 0.4), (96.0, 0.7, Curve, 0.0), (100.0, 0.42, Curve, -0.5), (127.5, 0.86, Curve, 0.6), (128.0, 0.72, Curve, 0.0), (192.0, 0.72, Curve, 0.0), (224.0, 0.3, Curve, -0.3)],
        );
        automate(&mut p, keys, ParamTarget::Device { device: chord_verb, param: 3 }, &[(96.0, 0.22, Curve, 0.0), (112.0, 0.5, Curve, 0.3), (128.0, 0.22, Hold, 0.0)]);
        p.track_mut(keys).unwrap().automation_open = true;

        device(&mut p, pad, "EQ", &[(eq::band(0, eq::GAIN), -6.0), (eq::band(2, eq::GAIN), 2.0)]);
        device(&mut p, pad, "Reverb", &[(0, 80.0), (1, 5.0), (3, 30.0)]);
        let parts = [
            clip(&mut p, ClipKind::Audio, "Pad", 0.0, 32.0, 16.0, &[]),
            clip(&mut p, ClipKind::Audio, "Pad", 96.0, 32.0, 16.0, &[]),
            clip(&mut p, ClipKind::Audio, "Pad", 192.0, 32.0, 16.0, &[]),
        ];
        p.track_mut(pad).unwrap().clips.extend(parts);

        let melody = [
            (0.0, 1.5, 79u8),
            (1.5, 0.5, 75),
            (2.0, 1.0, 77),
            (3.0, 1.0, 79),
            (4.0, 1.5, 77),
            (5.5, 0.5, 74),
            (6.0, 2.0, 70),
            (8.0, 1.5, 72),
            (9.5, 0.5, 75),
            (10.0, 1.0, 79),
            (11.0, 1.0, 80),
            (12.0, 1.5, 79),
            (13.5, 0.5, 77),
            (14.0, 2.0, 74),
        ];
        let melody: Vec<Note> = melody.iter().map(|&(t, len, pitch)| Note::new(pitch, t, len * 0.95, 0.75)).collect();
        device(&mut p, lead, "Polysynth", &[(poly::CUTOFF, 3500.0), (poly::RESONANCE, 25.0), (poly::ATTACK, 10.0), (poly::RELEASE, 400.0), (poly::GLIDE, 60.0), (poly::FILTER_ENV, 25.0), (poly::osc(0, poly::WAVE), 4.0), (poly::osc(0, poly::POSITION), 55.0), (poly::osc(1, poly::ON), 1.0), (poly::osc(1, poly::WAVE), 2.0), (poly::osc(1, poly::FINE), 8.0), (poly::osc(1, poly::LEVEL), 50.0)]);
        device(&mut p, lead, "Delay", &[(1, 40.0), (2, 28.0)]);
        device(&mut p, lead, "Reverb", &[(0, 60.0), (3, 25.0)]);
        let part = clip(&mut p, ClipKind::Midi, "Lead", 160.0, 32.0, 16.0, &melody);
        p.track_mut(lead).unwrap().clips.push(part);
        automate(&mut p, lead, ParamTarget::Pan, &[(160.0, 0.35, Curve, 0.0), (192.0, 0.65, Sine, 0.0)]);

        let vox_delay = {
            device(&mut p, vox, "EQ", &[(eq::band(0, eq::GAIN), -4.0), (eq::band(1, eq::GAIN), 1.5), (eq::band(2, eq::GAIN), 3.0)]);
            device(&mut p, vox, "Compressor", &[(0, -20.0), (1, 3.0), (4, 4.0)]);
            device(&mut p, vox, "Delay", &[(1, 40.0), (2, 15.0)])
        };
        let parts = [52.0, 84.0, 132.0, 148.0].map(|at| clip(&mut p, ClipKind::Audio, "Lead Take", at, 12.0, 12.0, &[]));
        p.track_mut(vox).unwrap().clips.extend(parts);
        let mut throws = vec![(0.0, 0.15, Curve, 0.0)];
        for end in [64.0, 96.0, 144.0, 160.0] {
            throws.push((end - 2.0, 0.55, Hold, 0.0));
            throws.push((end + 2.0, 0.15, Hold, 0.0));
        }
        automate(&mut p, vox, ParamTarget::Device { device: vox_delay, param: 2 }, &throws);

        device(&mut p, fx, "Delay", &[(1, 45.0), (2, 25.0)]);
        device(&mut p, fx, "Reverb", &[(0, 90.0), (1, 6.0), (3, 40.0)]);
        let mut build = clip(&mut p, ClipKind::Audio, "Riser", 24.0, 8.0, 8.0, &[]);
        build.offset = 8.0;
        let rise = clip(&mut p, ClipKind::Audio, "Riser", 112.0, 16.0, 16.0, &[]);
        p.track_mut(fx).unwrap().clips.extend([build, rise]);

        let transform = device(&mut p, visuals, "Transform", &[]);
        let grade = device(&mut p, visuals, "Color", &[]);
        let blur = device(&mut p, visuals, "Blur", &[]);
        let parts = [("Intro", 0.0, 32.0), ("Verse", 32.0, 64.0), ("Breakdown", 96.0, 32.0), ("Drop", 128.0, 64.0), ("Outro", 192.0, 32.0)]
            .map(|(name, start, length)| clip(&mut p, ClipKind::Video, name, start, length, 16.0, &[]));
        p.track_mut(visuals).unwrap().clips.extend(parts);
        automate(&mut p, visuals, ParamTarget::Device { device: transform, param: 4 }, &[(0.0, 0.0, Curve, 0.0), (16.0, 1.0, Curve, 0.3), (208.0, 1.0, Curve, 0.0), (224.0, 0.0, Curve, -0.3)]);
        automate(&mut p, visuals, ParamTarget::Device { device: transform, param: 2 }, &[(0.0, 0.25, Curve, 0.0), (128.0, 0.29, Hold, 0.0), (192.0, 0.25, Saw, 1.0)]);
        automate(&mut p, visuals, ParamTarget::Device { device: grade, param: 2 }, &[(0.0, 0.1, Curve, 0.0), (32.0, 0.5, Curve, 0.3), (192.0, 0.5, Curve, 0.0), (224.0, 0.0, Curve, 0.0)]);
        automate(&mut p, visuals, ParamTarget::Device { device: grade, param: 3 }, &[(128.0, 0.5, Curve, 0.0), (192.0, 0.62, Triangle, 0.0)]);
        automate(&mut p, visuals, ParamTarget::Device { device: blur, param: 0 }, &[(0.0, 0.25, Curve, 0.0), (16.0, 0.0, Curve, 0.0), (96.0, 0.0, Curve, 0.0), (127.75, 0.4, Curve, 0.5), (128.0, 0.0, Hold, 0.0)]);
        automate(&mut p, visuals, ParamTarget::Volume, &[(0.0, 0.62, Curve, 0.0), (32.0, 0.74, Curve, 0.3), (96.0, 0.74, Curve, 0.0), (104.0, 0.84, Curve, 0.0), (128.0, 0.76, Hold, 0.0)]);

        let unity = p.master.volume.normalize(0.0);
        automate(&mut p, master, ParamTarget::Volume, &[(208.0, unity, Curve, 0.0), (224.0, 0.35, Curve, 0.0)]);

        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_at_an_automated_pace_has_come_as_far_as_the_pace_was_fast() {
        let mut track = Track::new(Uid(1), "Video", Color32::WHITE);
        track.devices.push(Device::create("Displace", Uid(2)).unwrap());
        let target = ParamTarget::Device { device: Uid(2), param: displace::SPEED };
        let speed = track.param(target).unwrap().clone();
        assert!((track.summed(target, 1000.0) - 250.0).abs() < 1e-2, "at rest, as fast as it is set");
        // One a beat for four beats, and then two.
        let lane = track.ensure_lane(target);
        track.automation[lane].points = vec![AutomationPoint::new(0.0, speed.normalize(1.0)), AutomationPoint { shape: AutomationShape::Hold, ..AutomationPoint::new(4.0, speed.normalize(2.0)) }];
        for (beat, far) in [(0.0, 0.0), (3.0, 3.0), (4.0, 4.0), (6.03, 8.06), (500.0, 996.0)] {
            assert!((track.summed(target, beat) - far).abs() < 1e-2, "{} at beat {beat}, not {far}", track.summed(target, beat));
        }
        let steps: Vec<f64> = (0..200).map(|k| track.summed(target, 3.0 + k as f64 * 0.01)).collect();
        assert!(steps.windows(2).all(|w| (0.0..0.03).contains(&(w[1] - w[0]))), "and never jumps");
        // Nor by a sound, however loud it is now.
        let id = track.devices[0].add_modulator(Modulator::audio(None, vec![Modulation { target, amount: 0.5 }]));
        let mut loud = Followed::default();
        loud.set(Uid(2), track.devices[0].modulators[id].id, 1.0);
        let mut project = Project::empty();
        project.tracks.push(track);
        project.hear(&loud);
        let track = &project.tracks[0];
        assert!(track.live_value(target, 6.03) > track.automated_value(target, 6.03), "it is heard");
        assert!((track.summed(target, 6.03) - 8.06).abs() < 1e-2, "{}", track.summed(target, 6.03));
    }

    #[test]
    fn a_band_split_keeps_the_chain_on_a_band_it_has_no_more() {
        let mut track = Track::new(Uid(1), "Bass", Color32::WHITE);
        track.devices.push(Device::create("Band Split", Uid(2)).unwrap());
        let names = |track: &Track| track.listed_outputs(0).into_iter().map(|o| (o.1, o.2)).collect::<Vec<_>>();
        assert_eq!(names(&track), vec![("Low".into(), true), ("Mid".into(), true), ("High".into(), true)]);
        track.insert_in_chain(Device::create("Reverb", Uid(3)).unwrap(), Some(Branch { source: Uid(2), output: 2 }), 0);
        let bands = &mut track.devices[0].params[split::BANDS];
        bands.value = bands.normalize(0.0);
        assert_eq!(track.devices[0].bands(), 2);
        assert_eq!(names(&track), vec![("Low".into(), true), ("High".into(), true), ("Output 3".into(), false)], "the third band's chain stays, off");
        assert_eq!(track.devices[0].output_capacity(), split::MOST);
    }

    #[test]
    fn parallel_chains_go_with_the_device_whose_outputs_they_take() {
        let mut project = Project::empty();
        let drums = project.add_track("Drums");
        let machine = project.new_id();
        let (echo, crush, comp) = (project.new_id(), project.new_id(), project.new_id());
        let t = project.track_index(drums).unwrap();
        let track = &mut project.tracks[t];
        track.devices.push(Device::create("Drum Machine", machine).unwrap());
        track.devices.push(Device::create("Compressor", comp).unwrap());
        let kick = Some(Branch { source: machine, output: 0 });
        track.insert_in_chain(Device::create("Delay", echo).unwrap(), kick, 0);
        track.insert_in_chain(Device::create("Distortion", crush).unwrap(), kick, 0);
        let ids = |track: &Track, b| track.chain(b).iter().map(|i| track.devices[*i].id).collect::<Vec<_>>();
        assert_eq!(ids(track, kick), vec![crush, echo]);
        assert_eq!(ids(track, None), vec![machine, comp], "the track's chain leaves them out");
        let from = track.devices.iter().position(|d| d.id == echo).unwrap();
        track.move_to_chain(from, None, 2);
        assert_eq!((ids(track, kick), ids(track, None)), (vec![crush], vec![machine, comp, echo]));
        track.automation.push(AutomationLane::new(ParamTarget::Device { device: crush, param: 0 }));
        let copy = project.duplicate_tracks(&[drums])[0];
        let copied = project.track(copy).unwrap();
        let new_machine = copied.devices[0].id;
        assert_ne!(new_machine, machine);
        assert_eq!(copied.devices.iter().filter_map(|d| d.branch).map(|b| b.source).collect::<Vec<_>>(), vec![new_machine], "a copy's chain takes the copied machine's output");
        let track = &mut project.tracks[t];
        track.remove_device(machine);
        assert_eq!(ids(track, None), vec![comp, echo], "its chains go with it");
        assert!(track.devices.iter().all(|d| d.branch.is_none()) && track.automation.is_empty());
    }

    #[test]
    fn a_device_put_in_anothers_place_takes_over_what_goes_on_without_that() {
        let mut project = Project::empty();
        let (drums, bass) = (project.add_track("Drums"), project.add_track("Bass"));
        let mut add = |track: Uid, name: &str, branch: Option<Branch>| {
            let id = project.new_id();
            project.track_mut(track).unwrap().insert_in_chain(Device::create(name, id).unwrap(), branch, 99);
            id
        };
        let first = add(drums, "EQ", None);
        let split = add(drums, "Band Split", None);
        let last = add(drums, "Compressor", None);
        let on = |output: usize| Some(Branch { source: split, output });
        let (low, fourth) = (add(drums, "Delay", on(0)), add(drums, "Reverb", on(3)));
        let ducker = add(bass, "Ducker", None);
        project.set_key(ducker, Some(AudioSource::Output(Branch { source: split, output: 0 }))).unwrap();
        let track = project.track_mut(drums).unwrap();
        let at = |device: Uid, param: usize| ParamTarget::Device { device, param };
        track.automation.push(AutomationLane::new(at(split, 2)));
        track.automation.push(AutomationLane::new(at(low, 0)));
        let device = track.devices.iter_mut().find(|d| d.id == split).unwrap();
        device.enabled = false;
        device.add_modulator(Modulator { targets: vec![Modulation { target: at(split, 2), amount: 0.5 }], ..Modulator::new(1.0) });
        device.add_modulator(Modulator { targets: vec![Modulation { target: at(split, 2), amount: 0.5 }, Modulation { target: at(last, 0), amount: 0.5 }], ..Modulator::new(1.0) });

        let before = project.clone();
        assert!(project.replace_device(split, Device::create("Polysynth", Uid(900)).unwrap()).is_err(), "no instrument in an effect's place");
        assert!(project.replace_device(low, Device::create("Audio Layer", Uid(900)).unwrap()).is_err(), "no layers in a layer");
        assert!(project == before);

        project.replace_device(split, Device::create("Audio Layer", Uid(900)).unwrap()).unwrap();
        let track = project.track(drums).unwrap();
        let chain = |branch| track.chain(branch).iter().map(|i| track.devices[*i].id).collect::<Vec<_>>();
        assert_eq!(chain(None), [first, Uid(900), last]);
        assert_eq!(chain(Some(Branch { source: Uid(900), output: 0 })), [low], "the chains go on on the layers");
        assert_eq!(chain(Some(Branch { source: Uid(900), output: 3 })), [fourth]);
        let layers = track.devices.iter().find(|d| d.id == Uid(900)).unwrap();
        assert!(!layers.enabled, "off as what was there");
        assert_eq!(layers.modulators.iter().map(|m| m.targets.iter().map(|t| t.target).collect::<Vec<_>>()).collect::<Vec<_>>(), [vec![at(last, 0)]]);
        assert_eq!(track.automation.iter().map(|l| l.target).collect::<Vec<_>>(), [at(low, 0)]);
        let key = project.track(bass).unwrap().devices[0].sidechain;
        assert_eq!(key, Some(AudioSource::Output(Branch { source: Uid(900), output: 0 })), "what it keyed goes on");

        project.replace_device(Uid(900), Device::create("EQ", Uid(901)).unwrap()).unwrap();
        assert_eq!(project.track(drums).unwrap().devices.iter().map(|d| d.id).collect::<Vec<_>>(), [first, Uid(901), last], "one without outputs has no chains");
    }

    #[test]
    fn a_stand_in_plays_only_where_its_plugin_is_missing() {
        let mut p = Project::empty();
        let track = p.add_track("Bass");
        let device = |p: &mut Project, name: &str| {
            let id = p.new_id();
            Device::create(name, id).unwrap()
        };
        let mut serum = device(&mut p, "EQ");
        serum.plugin = Some(PluginRef { format: PluginFormat::Vst3, id: "serum".into(), path: Default::default(), state: None });
        let (serum, eq, delay) = (serum.clone(), device(&mut p, "EQ"), device(&mut p, "Delay"));
        let (original, stand_in) = (serum.id, eq.id);
        let t = p.track_mut(track).unwrap();
        t.devices = vec![serum, delay];
        t.set_stand_in(original, Some(eq));
        let order = |p: &Project| p.track(track).unwrap().devices.iter().map(|d| d.id).collect::<Vec<_>>();
        assert_eq!(order(&p)[..2], [original, stand_in], "it is right after it");
        let heard = |p: &Project| p.track(track).unwrap().devices.iter().filter(|d| d.on()).map(|d| d.id).collect::<Vec<_>>();
        assert!(p.spare_stand_ins(|_| true) && !p.spare_stand_ins(|_| true), "it says what changed");
        assert!(!heard(&p).contains(&stand_in));
        assert!(p.spare_stand_ins(|_| false));
        assert!(heard(&p).contains(&stand_in));
        p.track_mut(track).unwrap().devices[0].enabled = false;
        p.spare_stand_ins(|_| false);
        assert!(!heard(&p).contains(&stand_in), "off as what it stands in for is");
        // It goes where the plugin goes, and is saved with it.
        p.track_mut(track).unwrap().move_to_chain(0, None, 3);
        assert_eq!(order(&p)[1..], [original, stand_in]);
        let doc = crate::file::document(&p, &Default::default(), false);
        assert_eq!(crate::file::document(&crate::file::read_document(&doc).unwrap().0, &Default::default(), false), doc);
        let copy = p.duplicate_tracks(&[track])[0];
        let copied = p.track(copy).unwrap();
        assert_eq!(copied.devices[2].stands_in_for, Some(copied.devices[1].id), "a copy's stands in for the copied one");
        // Another takes its place; kept, it is a device as any other; or it goes with the plugin.
        let mut kept = p.clone();
        kept.track_mut(track).unwrap().keep_stand_in(original);
        assert!(!order(&kept).contains(&original) && kept.track(track).unwrap().devices.iter().all(|d| d.stands_in_for.is_none()));
        let reverb = device(&mut p, "Reverb");
        let reverb_id = reverb.id;
        p.track_mut(track).unwrap().set_stand_in(original, Some(reverb));
        assert_eq!(order(&p)[1..], [original, reverb_id]);
        p.track_mut(track).unwrap().remove_device(original);
        assert_eq!(order(&p).len(), 1);
    }

    fn project() -> (Project, Uid, Uid) {
        let mut p = Project::empty();
        let t = p.add_track("A");
        let clip = p.new_clip(ClipKind::Video, 4.0, 8.0);
        let id = clip.id;
        p.track_mut(t).unwrap().clips.push(clip);
        (p, t, id)
    }

    #[test]
    fn a_track_is_added_beside_another_in_its_group() {
        let mut p = Project::empty();
        let [a, b, c] = ["A", "B", "C"].map(|name| p.add_track(name));
        let g = p.group_tracks(&[b]).unwrap();
        let r = p.add_return(None);
        let place = |p: &Project, id: Uid| (p.track_index(id).unwrap(), p.track(id).unwrap().parent);
        // A, the group, B, C, the return.
        for (beside, below, at) in [(a, false, (0, None)), (a, true, (1, None)), (b, false, (2, Some(g))), (b, true, (3, Some(g))), (g, false, (1, None)), (g, true, (3, None)), (c, true, (4, None))] {
            let mut p = p.clone();
            let added = p.add_track_beside(beside, below).unwrap();
            assert_eq!(place(&p, added), at, "beside {beside:?}, below: {below}");
        }
        assert_eq!(p.add_track_beside(r, true), None);
    }

    #[test]
    fn tracks_move_as_blocks_into_and_out_of_groups() {
        let mut p = Project::empty();
        let a = p.add_track("A");
        let b = p.add_track("B");
        let c = p.add_track("C");
        let g = p.group_tracks(&[b]).unwrap();
        let names = |p: &Project| p.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>().join(" ");
        assert_eq!(names(&p), "A Group 1 B C");
        assert!(p.move_tracks(&[c], None, Some(g)));
        assert_eq!(names(&p), "A Group 1 B C");
        assert_eq!(p.track(c).unwrap().parent, Some(g));
        assert!(p.move_tracks(&[a], Some(c), Some(g)));
        assert_eq!(names(&p), "Group 1 B A C");
        assert!(p.move_tracks(&[g], None, None));
        assert_eq!(names(&p), "Group 1 B A C");
        assert!(!p.move_tracks(&[g], None, Some(g)));
        assert!(!p.move_tracks(&[g], Some(b), Some(g)));
        assert!(p.move_tracks(&[a, b], None, None));
        assert_eq!(names(&p), "Group 1 C B A");
        assert!(p.track(a).unwrap().parent.is_none() && p.track(b).unwrap().parent.is_none());
    }

    #[test]
    fn content_beats_map_to_the_nearest_pass() {
        let mut clip = Clip::new(Uid(1), "x".into(), ClipKind::Midi, 8.0, 12.0);
        clip.offset = 1.0;
        assert_eq!(clip.project_beat(3.0, 0.0), 10.0);
        clip.loop_region = Some((0.0, 4.0));
        assert_eq!(clip.project_beat(2.0, 0.0), 9.0);
        assert_eq!(clip.project_beat(2.0, 14.0), 13.0);
        assert_eq!(clip.project_beat(9.0, 0.0), 16.0);
    }

    #[test]
    fn looped_clips_expand_into_repeating_pieces() {
        let mut clip = Clip::new(Uid(1), "x".into(), ClipKind::Midi, 8.0, 10.0);
        clip.offset = 1.0;
        assert_eq!(clip.pieces().len(), 1);
        clip.loop_region = Some((0.0, 4.0));
        let pieces: Vec<(f64, f64, f64)> = clip.pieces().iter().map(|p| (p.start, p.end, p.content)).collect();
        assert_eq!(pieces, vec![(8.0, 11.0, 1.0), (11.0, 15.0, 0.0), (15.0, 18.0, 0.0)]);
        assert_eq!(clip.content_at(3.5), 0.5);
        clip.offset = -1.0;
        assert_eq!(clip.content_at(0.0), 3.0);
        let trimmed = clip.trimmed(12.0, 18.0).unwrap();
        assert_eq!(trimmed.pieces()[0].content, 3.0);
    }

    #[test]
    fn a_looped_clip_fades_in_every_pass() {
        let mut p = Project::empty();
        let t = p.add_track("A");
        let mut clip = p.new_clip(ClipKind::Audio, 8.0, 10.0);
        (clip.offset, clip.fade_in, clip.fade_out) = (1.0, 1.0, 2.0);
        // What the loop's pass has is nothing without a loop.
        clip.loop_fades = (4.0, 4.0);
        let ends = |c: &Clip| [8.0, 9.0, 18.0].map(|b| c.fade_gain(b));
        assert_eq!(ends(&clip), [0.0, 1.0, 0.0], "without a loop, at its ends");
        clip.set_loop(Some((0.0, 4.0)));
        (clip.fade_in, clip.fade_out) = (0.0, 0.0);
        clip.loop_fades = (1.0, 2.0);
        let id = clip.id;
        p.track_mut(t).unwrap().clips.push(clip);
        // Passes start at 7, 11 and 15; it starts a beat into the first and ends within the last.
        let near = |a: f32, b: f32| (a - b).abs() < 1e-6;
        let whole = p.clip(id).unwrap().clone();
        let half = fade_curve(0.5) as f32;
        for (beat, gain) in [(8.0, 1.0), (9.0, 1.0), (10.0, half), (11.0, 0.0), (11.5, half), (12.5, 1.0), (14.0, half), (15.0, 0.0), (16.5, 1.0)] {
            assert!(near(whole.fade_gain(beat), gain), "{beat}: {}", whole.fade_gain(beat));
        }
        let beats = || (0..100).map(|i| 8.0 + i as f64 * 0.1);
        // Split, joined or played by the launcher it fades where it did.
        let looped = launcher::looped(&whole, 4.0, 8.0, 8.0, 18.0);
        assert!(beats().all(|b| near(looped.fade_gain(b), whole.fade_gain(b))));
        let right = p.split_clip(id, 12.6).unwrap();
        let heard = |p: &Project, b: f64| {
            let c = p.track(t).unwrap().clips.iter().find(|c| b >= c.start - 1e-9 && b < c.end() - 1e-9).unwrap();
            let slices: f32 = c.content.slices().sounding(c.content_at(b - c.start), c.visible_content()).iter().map(|s| s.1).sum();
            c.fade_gain(b) * slices
        };
        assert!(beats().all(|b| near(heard(&p, b), whole.fade_gain(b))) && p.clip(right).is_some());
        p.join_range(8.0, 18.0, &[t]).unwrap();
        assert_eq!(p.track(t).unwrap().clips.len(), 1);
        // But for a fade the clip ends in the middle of: a slice's are whole.
        for b in beats().filter(|b| *b < 17.0) {
            assert!((heard(&p, b) - whole.fade_gain(b)).abs() < 1e-3, "{b}: {} for {}", heard(&p, b), whole.fade_gain(b));
        }
    }

    #[test]
    fn settling_trims_splits_and_removes_overlapped_clips() {
        let mut p = Project::empty();
        let t = p.add_track("A");
        let add = |p: &mut Project, start: f64, length: f64| {
            let c = p.new_clip(ClipKind::Midi, start, length);
            let id = c.id;
            p.track_mut(t).unwrap().clips.push(c);
            id
        };
        let left = add(&mut p, 0.0, 4.0);
        let around = add(&mut p, 6.0, 8.0);
        let inside = add(&mut p, 20.0, 1.0);
        let winner = add(&mut p, 2.0, 20.0);
        p.settle(&[winner]);
        let spans: Vec<(f64, f64)> = {
            let mut v: Vec<(f64, f64)> = p.track(t).unwrap().clips.iter().map(|c| (c.start, c.end())).collect();
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            v
        };
        assert_eq!(spans, vec![(0.0, 2.0), (2.0, 22.0)]);
        assert!(p.clip(left).is_some() && p.clip(around).is_none() && p.clip(inside).is_none());
        let small = add(&mut p, 10.0, 2.0);
        p.settle(&[small]);
        let mut v: Vec<(f64, f64, f64)> = p.track(t).unwrap().clips.iter().map(|c| (c.start, c.end(), c.offset)).collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(v, vec![(0.0, 2.0, 0.0), (2.0, 10.0, 0.0), (10.0, 12.0, 0.0), (12.0, 22.0, 10.0)]);
        let tail = add(&mut p, 30.0, 4.0);
        let head = add(&mut p, 28.0, 4.0);
        p.settle(&[head]);
        let kept = p.clip(tail).unwrap();
        assert_eq!((kept.start, kept.length, kept.offset), (32.0, 2.0, 2.0));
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
        // Its beginning taken away, it is still the clip an editor has open.
        p.delete_range(3.0, 5.0, &[t]);
        let c = p.clip(id).unwrap();
        assert_eq!((c.start, c.end(), c.offset), (5.0, 6.0, 1.0));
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
        m.warp_to_beats(&beats, Some(2), bpm, 4, 0.0);
        assert_eq!(m.stretch, StretchMode::Tonal);
        let first = m.markers[0].beat;
        assert!((first - 1.3 * bpm / 60.0).abs() <= 2.0);
        assert_eq!((m.markers[2].beat as i64) % 4, 0);
        for (k, t) in beats.iter().enumerate() {
            assert!((m.beat_at(*t, 0.5) - (first + k as f64)).abs() < 1e-9);
        }
    }

    #[test]
    fn a_stretched_clip_plays_its_file_evenly_at_the_song_tempo() {
        let spb = 0.5;
        let mut m = MediaRef { tempo: Some(100.0), ..Default::default() };
        assert!(m.stretched() && !m.warped());
        assert!((m.source_at(4.0, spb) - 2.4).abs() < 1e-9);
        assert!((m.beat_at(2.4, spb) - 4.0).abs() < 1e-9);
        assert_eq!(m.timing_label().as_deref(), Some("Stretched · 100 BPM · Tonal"));
        // Warping a stretched clip starts from the stretch, and then the warp counts.
        m.ensure_markers(8.0, spb);
        assert!(m.warped() && !m.stretched());
        assert!((m.source_at(4.0, spb) - 2.4).abs() < 1e-9);
        m.markers.clear();
        m.stretch = StretchMode::Off;
        assert_eq!(m.source_at(4.0, spb), 2.0);
        assert_eq!(m.playback(), StretchMode::Off);
    }

    #[test]
    fn stretching_a_clip_keeps_the_same_part_of_the_file() {
        let spb = 0.5;
        let mut clip = Clip::new(Uid(1), "Loop".into(), ClipKind::Audio, 8.0, 4.0);
        clip.offset = 1.0;
        let window = |c: &Clip| match &c.content {
            ClipContent::Audio(m) => (m.source_at(c.offset, spb), m.source_at(c.offset + c.length, spb)),
            _ => unreachable!(),
        };
        let before = window(&clip);
        clip.stretch_to(8.0, spb);
        let after = window(&clip);
        assert!((before.0 - after.0).abs() < 1e-9 && (before.1 - after.1).abs() < 1e-9, "{before:?} {after:?}");
        assert_eq!((clip.start, clip.length), (8.0, 8.0));
        let ClipContent::Audio(m) = &clip.content else { unreachable!() };
        assert!(m.stretched() && (m.tempo.unwrap() - 240.0).abs() < 1e-9);
        // A warped clip keeps its warp, scaled.
        let mut warped = Clip::new(Uid(2), "Warped".into(), ClipKind::Audio, 0.0, 4.0);
        if let ClipContent::Audio(m) = &mut warped.content {
            m.enable_warp(4.0, spb);
        }
        warped.stretch_to(2.0, spb);
        let ClipContent::Audio(m) = &warped.content else { unreachable!() };
        assert!(m.warped() && (m.source_at(2.0, spb) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn stretching_an_animation_spreads_its_frames() {
        let mut clip = Clip::new(Uid(1), "Drawn".into(), ClipKind::Animation, 4.0, 4.0);
        clip.offset = 1.0;
        clip.fade_in = 0.5;
        let ClipContent::Animation(d) = &mut clip.content else { unreachable!() };
        for beat in [1.0, 2.0, 4.0] {
            d.add_stroke(beat, Stroke::plain([0, 0, 0, 255], 4.0, vec![[0.5, 0.5]]));
        }
        let shown = |c: &Clip, t: f64| match &c.content {
            ClipContent::Animation(d) => d.shown(c.content_at(t)).map(|s| std::sync::Arc::as_ptr(&s)),
            _ => unreachable!(),
        };
        let before: Vec<_> = (0..8).map(|i| shown(&clip, i as f64 * 0.5)).collect();
        clip.stretch_to(8.0, 0.5);
        let ClipContent::Animation(d) = &clip.content else { unreachable!() };
        assert_eq!(d.frames.iter().map(|f| f.beat).collect::<Vec<_>>(), vec![2.0, 4.0, 8.0]);
        assert_eq!((clip.offset, clip.fade_in, clip.length), (2.0, 1.0, 8.0));
        let after: Vec<_> = (0..8).map(|i| shown(&clip, i as f64)).collect();
        assert_eq!(before, after, "the same frames, each held twice as long");
        // A warped one keeps its frames and stretches its warp.
        let ClipContent::Animation(d) = &mut clip.content else { unreachable!() };
        d.enable_warp(10.0);
        clip.stretch_to(16.0, 0.5);
        let ClipContent::Animation(d) = &clip.content else { unreachable!() };
        assert_eq!(d.frames.iter().map(|f| f.beat).collect::<Vec<_>>(), vec![2.0, 4.0, 8.0]);
        assert_eq!(d.markers.iter().map(|m| (m.beat, m.source)).collect::<Vec<_>>(), vec![(0.0, 0.0), (20.0, 10.0)]);
        let stretched: Vec<_> = (0..8).map(|i| shown(&clip, i as f64 * 2.0)).collect();
        assert_eq!(before, stretched);
    }

    #[test]
    fn tempos_are_read_from_sample_names() {
        use std::path::Path;
        assert_eq!(named_tempo(Path::new("/s/Kick_Loop_128_BPM.wav")), Some((128.0, true)));
        assert_eq!(named_tempo(Path::new("/s/techno-120bpm/hats 03.wav")), Some((120.0, true)));
        assert_eq!(named_tempo(Path::new("/s/loops/loop126.wav")), Some((126.0, false)));
        assert_eq!(named_tempo(Path::new("/s/one shots/Kick 01.wav")), None);
        assert_eq!(named_tempo(Path::new("/s/808 kick.wav")), None);
        // The name wins when marked or agreeing, the sound when the name is only a number.
        assert_eq!(tempo_of(Some(100.0), Some((126.0, true))), Some(126.0));
        assert_eq!(tempo_of(Some(63.2), Some((126.0, false))), Some(126.0));
        assert_eq!(tempo_of(Some(100.0), Some((126.0, false))), Some(100.0));
        assert_eq!(tempo_of(None, Some((126.0, false))), Some(126.0));
    }

    #[test]
    fn files_are_stretched_as_little_as_can_be() {
        // Doubled or halved toward the song.
        assert!((fit_tempo(87.0, 0.0, 174.0) - 174.0).abs() < 1e-9);
        assert!((fit_tempo(170.0, 0.0, 120.0) - 85.0).abs() < 1e-9);
        assert!((fit_tempo(124.0, 0.0, 128.0) - 124.0).abs() < 1e-9);
        // A loop of whole beats gets the tempo that makes it so.
        assert!((fit_tempo(125.7, 16.0 * 60.0 / 126.0, 126.0) - 126.0).abs() < 1e-9);
    }

    #[test]
    fn warping_a_slice_keeps_its_audio_window() {
        let spb = 0.5;
        let mut clip = Clip::new(Uid(1), "Loop".into(), ClipKind::Audio, 8.0, 4.0);
        clip.offset = 4.0;
        let beats: Vec<f64> = (0..40).map(|k| 0.1 + k as f64 * 0.48).collect();
        let window = |c: &Clip| match &c.content {
            ClipContent::Audio(m) => (m.source_at(c.offset, spb), m.source_at(c.offset + c.length, spb)),
            _ => unreachable!(),
        };
        let before = window(&clip);
        clip.retime(spb, |m, origin| m.warp_to_beats(&beats, None, 125.0, 4, origin));
        let after = window(&clip);
        assert!((before.0 - after.0).abs() < 1e-6 && (before.1 - after.1).abs() < 1e-6, "{before:?} {after:?}");
        assert!((clip.length - 4.0 * 0.5 / 0.48).abs() < 0.05, "slice became {} beats", clip.length);
        assert_eq!(clip.start - clip.offset, 4.0);
    }

    #[test]
    fn what_is_on_the_grid_is_heard_through_the_swing_and_found_again() {
        let mut p = Project::empty();
        let mut m = p.meter_at(0.0);
        m.swing = 1.0;
        p.set_meter_at(0.0, m);
        let notes = p.new_clip(ClipKind::Midi, 0.0, 4.0);
        let recorded = p.new_clip(ClipKind::Audio, 0.0, 4.0);
        let late = p.heard_beat(&notes, 0.25);
        assert!(late > 0.25 + 1e-6, "a swung sixteenth is heard late: {late}");
        assert!((p.written_beat(&notes, late) - 0.25).abs() < 1e-9, "and found again where it was written");
        assert_eq!(p.heard_beat(&recorded, 0.25), 0.25, "what plays as recorded doesn't swing");
    }

    #[test]
    fn quantizing_follows_the_timeline_grid() {
        let mut m = MediaRef::default();
        m.quantize(&[0.6], 8.0, 1.0, 1.0, 0.5, 0.25);
        assert!((m.beat_at(0.6, 0.5) - 0.75).abs() < 1e-9);
    }

    #[test]
    fn quantize_snaps_transients_to_grid() {
        let mut m = MediaRef::default();
        let spb = 0.5;
        let transients = [0.52, 0.98, 1.27, 2.01, 3.3];
        let n = m.quantize(&transients, 8.0, 1.0, 1.0, spb, 0.0);
        assert_eq!(n, 5);
        assert_eq!(m.stretch, StretchMode::Tonal);
        for t in [0.52, 0.98, 2.01] {
            let beat = m.beat_at(t, spb);
            assert!((beat - beat.round()).abs() < 1e-9, "{t} -> {beat}");
        }
        let half = MediaRef::default().quantize(&[0.55], 8.0, 1.0, 0.5, spb, 0.0);
        assert_eq!(half, 1);
        let mut h = MediaRef::default();
        h.quantize(&[0.55], 8.0, 1.0, 0.5, spb, 0.0);
        assert!((h.beat_at(0.55, spb) - 1.05).abs() < 1e-9);
        assert!(h.markers.windows(2).all(|w| w[0].beat < w[1].beat && w[0].source < w[1].source));
    }

    #[test]
    fn hits_are_quantized_where_the_slices_have_them_heard() {
        let spb = 0.5;
        let hits: Vec<f64> = (1..40).map(|k| k as f64 * 0.25 + if k % 2 == 0 { 0.02 } else { -0.015 }).collect();
        for reversed in [false, true] {
            let mut clip = Clip::new(Uid(1), "a".into(), ClipKind::Audio, 0.25, 12.0);
            let slices = clip.content.slices_mut();
            let second = slices.cut(6.3, (0.0, 20.0)).unwrap();
            let rest = slices.cut(12.0, (0.0, 20.0)).unwrap();
            let first = slices.at(0.0).unwrap().id;
            slices.remove(rest);
            slices.slip(second, 12.17);
            slices.slip(first, 0.4);
            if reversed {
                slices.flip(second);
            }
            assert!(clip.quantize(&hits, 0.5, 1.0, spb) > 10);
            let ClipContent::Audio(m) = &clip.content else { unreachable!() };
            let (a, b) = clip.visible_content();
            let mut heard = 0;
            for t in &hits {
                for (c, slice) in m.slices.heard_at(m.beat_at(*t, spb)) {
                    let edge = m.slices.get(slice.unwrap()).unwrap();
                    if c < a + 0.01 || c > b - 0.01 || c < edge.start + 0.01 || c > edge.end() - 0.01 {
                        continue;
                    }
                    let at = clip.start + c - clip.offset;
                    assert!((at * 2.0 - (at * 2.0).round()).abs() < 1e-6, "{t} is heard at {at}, reversed {reversed}");
                    heard += 1;
                }
            }
            assert!(heard > 15, "{heard}");
            assert!(m.slices.windows(2).all(|w| (w[0].end() - w[1].start).abs() < 1e-9), "{:?}", &m.slices[..]);
        }
    }

    #[test]
    fn sections_change_meter_from_their_bar_on() {
        let mut p = Project::empty();
        p.scale = Some(Scale { root: 0, kind: ScaleKind::Major });
        assert_eq!(p.add_section(9.0), Some(8.0));
        assert_eq!(p.add_section(8.0), None);
        let mut m = p.meter_at(10.0);
        m.beats_per_bar = 3;
        m.swing = 0.5;
        m.scale = Some(Scale { root: 9, kind: ScaleKind::Minor });
        p.set_meter_at(10.0, m);
        assert_eq!(p.meter_at(7.9).beats_per_bar, 4);
        assert_eq!(p.meter_at(7.9).scale.unwrap().root, 0);
        assert_eq!(p.meter_at(8.0).beats_per_bar, 3);
        assert_eq!(p.bars().bar_at(14.0), (4, 14.0, 3.0));
        assert_eq!(p.add_section(14.5), Some(14.0));
        assert_eq!(p.meter_at(15.0).swing, 0.5);
        assert_eq!(p.move_section(14.0, 8.0), 14.0);
        assert_eq!(p.move_section(14.0, 20.0), 20.0);
        let mut base = p.meter_at(1.0);
        base.swing = 0.2;
        p.set_meter_at(1.0, base);
        assert_eq!(p.swing, 0.2);
        assert_eq!(p.meter_at(9.0).swing, 0.5);
        p.remove_section(8.0);
        assert_eq!(p.meter_at(9.0).beats_per_bar, 4);
        assert_eq!(p.meters().len(), 2);
    }

    #[test]
    fn groups_nest_move_and_dissolve_as_blocks() {
        let mut p = Project::empty();
        let a = p.add_track("A");
        let b = p.add_track("B");
        let c = p.add_track("C");
        let d = p.add_track("D");
        let names = |p: &Project| p.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>().join(" ");
        let g = p.group_tracks(&[b, c]).unwrap();
        assert_eq!(names(&p), "A Group 1 B C D");
        assert_eq!(p.depth(p.track_index(c).unwrap()), 1);
        let inner = p.group_tracks(&[c]).unwrap();
        assert_eq!(names(&p), "A Group 1 B Group 2 C D");
        assert_eq!(p.depth(p.track_index(c).unwrap()), 2);
        assert_eq!(p.block_end(p.track_index(g).unwrap()), 5);
        assert!(p.move_into(d, Some(inner)));
        assert_eq!(names(&p), "A Group 1 B Group 2 C D");
        assert!(p.is_inside(d, g));
        assert!(!p.move_into(g, Some(inner)));
        assert!(p.shift_track(g, true));
        assert_eq!(names(&p), "Group 1 B Group 2 C D A");
        assert!(p.shift_track(a, true));
        assert_eq!(names(&p), "A Group 1 B Group 2 C D");
        p.track_mut(inner).unwrap().collapsed = true;
        assert!(p.hidden(p.track_index(d).unwrap()));
        assert!(!p.hidden(p.track_index(b).unwrap()));
        p.ungroup(inner);
        assert_eq!(names(&p), "A Group 1 B C D");
        assert_eq!(p.track(c).unwrap().parent, Some(g));
        p.remove_track(g);
        assert_eq!(names(&p), "A");
    }

    #[test]
    fn linked_clips_stay_clones_but_keep_their_own_placement() {
        let mut p = Project::empty();
        let t = p.add_track("Keys");
        let mut a = p.new_clip(ClipKind::Midi, 0.0, 4.0);
        if let ClipContent::Midi(m) = &mut a.content {
            m.add(Note::new(60, 0.0, 1.0, 0.8));
        }
        let mut b = a.clone();
        b.id = p.new_id();
        b.start = 8.0;
        b.name = "Other name".into();
        let mut odd = a.clone();
        odd.id = p.new_id();
        odd.length = 2.0;
        let (ai, bi, oi) = (a.id, b.id, odd.id);
        p.track_mut(t).unwrap().clips.extend([a, b, odd]);
        assert_eq!(p.link_clips(&[ai, bi, oi]), 2, "only the two identical clips link");
        assert_eq!(p.clip(bi).unwrap().name, p.clip(ai).unwrap().name);
        assert!(p.clip(oi).unwrap().link.is_none());

        let mut state = p.sync_links(&HashMap::new());
        if let ClipContent::Midi(m) = &mut p.clip_mut(bi).unwrap().content {
            m.add(Note::new(67, 2.0, 1.0, 0.8));
        }
        p.clip_mut(ai).unwrap().fade_in = 0.5;
        state = p.sync_links(&state);
        let notes = |p: &Project, id| match &p.clip(id).unwrap().content {
            ClipContent::Midi(m) => m.notes.len(),
            _ => 0,
        };
        assert_eq!(notes(&p, ai), 2, "a note added to one clone appears in the other");
        assert_eq!((p.clip(ai).unwrap().start, p.clip(bi).unwrap().start), (0.0, 8.0), "placements stay apart");
        assert_eq!(p.clip(bi).unwrap().fade_in, 0.0, "fades belong to each placement");
        let right = p.split_clip(bi, 10.0).unwrap();
        assert_eq!(p.clip(right).unwrap().link, p.clip(bi).unwrap().link, "both halves of a split clone stay linked");
        state = p.sync_links(&state);
        assert_eq!(p.unlink_clips(&[bi]), 1);
        if let ClipContent::Midi(m) = &mut p.clip_mut(bi).unwrap().content {
            m.notes.clear();
        }
        p.sync_links(&state);
        assert_eq!(notes(&p, ai), 2, "an unlinked clip no longer edits the others");
    }

    #[test]
    fn duplicating_a_track_copies_everything_with_fresh_ids() {
        let mut p = Project::empty();
        let kick = p.add_track("Kick");
        let group = p.add_group("Synths", None);
        let bass = p.add_track_in("Bass 2", Some(group));
        let mut synth = Device::create("Polysynth", p.new_id()).unwrap();
        synth.params[0].value = 0.123;
        synth.plugin = None;
        let mut duck = Device::create("Ducker", p.new_id()).unwrap();
        duck.sidechain = Some(AudioSource::Track(kick));
        let (synth_id, duck_id) = (synth.id, duck.id);
        let clip = p.new_clip(ClipKind::Midi, 0.0, 4.0);
        let t = p.track_mut(bass).unwrap();
        t.devices.extend([synth, duck]);
        t.clips.push(clip);
        let lane = t.ensure_lane(ParamTarget::Device { device: synth_id, param: 0 });
        t.automation[lane].points.push(AutomationPoint::new(1.0, 0.5));
        let before = p.tracks.len();

        let made = p.duplicate_tracks(&[group]);
        assert_eq!(p.tracks.len(), before + 2, "the group comes with its child");
        let copy = p.track_index(made[0]).unwrap();
        assert_eq!(copy, p.track_index(bass).unwrap() + 1, "inserted right after the original block");
        assert_eq!(p.tracks[copy].name, "Synths 2");
        let child = &p.tracks[copy + 1];
        assert_eq!((child.name.as_str(), child.parent), ("Bass 2", Some(made[0])), "only the copied top track is renamed; children hang off the copy");
        let original = p.track(bass).unwrap();
        assert_ne!(child.id, original.id);
        assert_ne!(child.clips[0].id, original.clips[0].id);
        assert_eq!(child.clips[0].content, original.clips[0].content);
        let (new_synth, new_duck) = (&child.devices[0], &child.devices[1]);
        assert!(new_synth.id != synth_id && new_duck.id != duck_id);
        assert_eq!(new_synth.params, original.devices[0].params);
        assert_eq!(new_duck.sidechain, Some(AudioSource::Track(kick)), "a sidechain from outside the copy keeps its source");
        assert_eq!(child.automation[0].target, ParamTarget::Device { device: new_synth.id, param: 0 }, "automation follows the copied device");
        assert_eq!(child.automation[0].points, original.automation[0].points);
        assert_eq!(numbered("Bass"), "Bass 2");
        assert_eq!(numbered("Bass 2"), "Bass 3");
    }

    #[test]
    fn mute_and_solo_follow_the_group_tree() {
        let mut p = Project::empty();
        let a = p.add_track("A");
        let b = p.add_track("B");
        let c = p.add_track("C");
        let g = p.group_tracks(&[a, b]).unwrap();
        p.track_mut(g).unwrap().mute = true;
        assert_eq!(p.audible(), vec![false, false, false, true]);
        p.track_mut(g).unwrap().mute = false;
        p.track_mut(b).unwrap().solo = true;
        let order: Vec<Uid> = p.tracks.iter().map(|t| t.id).collect();
        let audible: std::collections::HashMap<Uid, bool> = order.into_iter().zip(p.audible()).collect();
        assert!(audible[&g] && audible[&b] && !audible[&a] && !audible[&c]);
    }
}

#[cfg(test)]
mod slice_tests {
    use super::*;

    #[test]
    fn next_jump_finds_reversed_parts_and_loop_wraps() {
        let mut clip = Clip::new(Uid(1), "v".into(), ClipKind::Video, 0.0, 12.0);
        clip.reverse_content(4.0, 8.0);
        let near = |a: Option<f64>, b: f64| a.is_some_and(|a| (a - b).abs() < 1e-6);
        assert!(near(clip.next_jump(2.0, 4.0), 4.0));
        assert!(near(clip.next_jump(6.0, 4.0), 8.0));
        assert_eq!(clip.next_jump(0.0, 3.0), None);
        assert_eq!(clip.next_jump(9.0, 4.0), None);
        let mut looped = Clip::new(Uid(2), "l".into(), ClipKind::Video, 0.0, 12.0);
        looped.loop_region = Some((0.0, 4.0));
        assert!(near(looped.next_jump(3.0, 2.0), 0.0));
    }

    #[test]
    fn clip_reverse_follows_the_clip_window_and_reverses_midi() {
        let mut clip = Clip::new(Uid(1), "a".into(), ClipKind::Midi, 8.0, 4.0);
        if let ClipContent::Midi(m) = &mut clip.content {
            m.add(Note::new(60, 0.0, 1.0, 0.8));
            m.add(Note::new(62, 2.0, 0.5, 0.8));
        }
        assert!(clip.reverse_range(8.0, 12.0, View::Song));
        let ClipContent::Midi(m) = &clip.content else { unreachable!() };
        assert_eq!(m.notes.iter().map(|n| (n.pitch, n.start)).collect::<Vec<_>>(), vec![(60, 0.0), (62, 2.0)], "the notes stay as written");
        let mut track = Track::new(Uid(3), "t", Color32::WHITE);
        track.clips.push(clip.clone());
        let heard: Vec<(u8, f64)> = track.laid_notes(&|_, _| true).iter().map(|n| (n.pitch, n.start)).collect();
        assert_eq!(heard, vec![(62, 9.5), (60, 11.0)], "and play through the clip's slices backwards");
        let mut audio = Clip::new(Uid(2), "b".into(), ClipKind::Audio, 8.0, 4.0);
        audio.offset = 2.0;
        audio.fade_in = 1.0;
        assert!(audio.reverse_range(8.0, 12.0, View::Song));
        let ClipContent::Audio(m) = &audio.content else { unreachable!() };
        assert_eq!(m.slices.play(2.0), Some(6.0));
        assert!((audio.fade_gain(8.0)).abs() < 1e-6 && (audio.fade_gain(9.5) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn an_edit_to_the_original_plays_in_every_slice_of_its_part() {
        let mut clip = Clip::new(Uid(1), "a".into(), ClipKind::Midi, 0.0, 8.0);
        let extent = clip.visible_content();
        let ClipContent::Midi(m) = &mut clip.content else { unreachable!() };
        m.add(Note::new(60, 0.5, 0.5, 0.8));
        let second = m.slices.cut(4.0, extent).unwrap();
        let first = m.slices.at(1.0).unwrap().id;
        m.slices.remove(second);
        let copy = m.slices.duplicate(first, 4.0).unwrap();
        assert_eq!(m.slices.get(copy).unwrap().source, 0.0);
        m.notes[0].pitch = 62;
        let mut track = Track::new(Uid(3), "t", Color32::WHITE);
        track.clips.push(clip);
        let heard: Vec<(u8, f64)> = track.laid_notes(&|_, _| true).iter().map(|n| (n.pitch, n.start)).collect();
        assert_eq!(heard, vec![(62, 0.5), (62, 4.5)]);
    }
}

#[cfg(test)]
mod modulation_tests {
    use super::*;

    #[test]
    fn a_notes_expression_moves_its_instruments_parameters_note_by_note_and_the_rest_by_the_latest() {
        let mut p = Project::empty();
        let t = p.add_track("Synth");
        let (synth, eq) = (p.new_id(), p.new_id());
        let track = p.track_mut(t).unwrap();
        track.insert_device(Device::create("Polysynth", synth).unwrap());
        track.insert_device(Device::create("EQ", eq).unwrap());
        // A new Polysynth's pressure and timbre brighten each note.
        assert_eq!(track.devices[0].modulators.iter().map(|m| m.source).collect::<Vec<_>>(), [ModSource::Pressure, ModSource::Timbre]);
        let cutoff = ParamTarget::Device { device: synth, param: poly::CUTOFF };
        assert!(track.moved_per_note(0, cutoff));
        assert!(!track.moved_per_note(0, ParamTarget::Device { device: synth, param: poly::FILTER }), "not a choice");
        assert!(!track.moved_per_note(0, ParamTarget::Device { device: synth, param: poly::CHORUS }), "nor the chorus over every note");
        assert!(!track.moved_per_note(0, ParamTarget::Device { device: eq, param: 0 }), "nor another device's");
        assert!(!track.moved_per_note(1, ParamTarget::Device { device: eq, param: 0 }), "nor an effect's own");
        assert_eq!(track.live_value(cutoff, 0.0), None, "it moves nothing for the song, only by notes");
    }

    #[test]
    fn modulators_move_parameters_from_where_automation_has_them() {
        let mut p = Project::empty();
        let t = p.add_track("Synth");
        let (synth, eq) = (p.new_id(), p.new_id());
        let track = p.track_mut(t).unwrap();
        track.insert_device(Device::create("Polysynth", synth).unwrap());
        track.insert_device(Device::create("EQ", eq).unwrap());
        let resonance = ParamTarget::Device { device: synth, param: poly::RESONANCE };
        assert_eq!(track.live_value(resonance, 0.0), None, "a parameter left alone rests at its value");
        let mut lfo = Modulator::new(4.0);
        lfo.set_amount(resonance, 0.5);
        lfo.set_amount(ParamTarget::Pan, -1.0);
        track.devices[1].modulators.push(lfo);
        let base = track.param(resonance).unwrap().value;
        assert!((track.live_value(resonance, 2.0).unwrap() - (base + 0.5)).abs() < 1e-6, "the top of the cycle moves it by the whole amount");
        assert!((track.live_value(resonance, 4.0).unwrap() - base).abs() < 1e-6);
        assert_eq!(track.live_value(ParamTarget::Pan, 2.0), Some(0.0), "and no further than the range");
        let lane = track.ensure_lane(resonance);
        track.automation[lane].points = vec![AutomationPoint::new(0.0, 0.25)];
        assert!((track.live_value(resonance, 1.0).unwrap() - 0.5).abs() < 1e-6, "from the automated value");

        let copy = p.duplicate_tracks(&[t])[0];
        let copied = p.track(copy).unwrap();
        let new_synth = copied.devices[0].id;
        assert_eq!(copied.devices[1].modulators[0].targets[0].target, ParamTarget::Device { device: new_synth, param: poly::RESONANCE }, "a copied modulator moves the copied device");

        let track = p.track_mut(t).unwrap();
        track.remove_device(synth);
        assert_eq!(track.devices[0].modulators[0].targets.len(), 1, "a removed device's parameters are unmapped");
    }
}
