use std::path::{Path, PathBuf};

use eframe::egui::Color32;

use super::Uid;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum ClipKind {
    Midi,
    Audio,
    Video,
}

impl ClipKind {
    pub const ALL: [ClipKind; 3] = [ClipKind::Midi, ClipKind::Audio, ClipKind::Video];

    pub fn label(self) -> &'static str {
        match self {
            ClipKind::Midi => "MIDI",
            ClipKind::Audio => "Audio",
            ClipKind::Video => "Video",
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            ClipKind::Midi => &["mid", "midi"],
            ClipKind::Audio => &["wav", "flac", "mp3", "ogg", "opus", "aif", "aiff", "m4a"],
            ClipKind::Video => &["mp4", "mov", "mkv", "webm", "avi", "m4v", "mpg", "mpeg"],
        }
    }

    pub fn from_path(path: &Path) -> Option<ClipKind> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        [ClipKind::Audio, ClipKind::Video]
            .into_iter()
            .find(|k| k.extensions().contains(&ext.as_str()))
    }

    pub fn default_color(self) -> Color32 {
        match self {
            ClipKind::Midi => Color32::from_rgb(222, 147, 95),
            ClipKind::Audio => Color32::from_rgb(129, 162, 190),
            ClipKind::Video => Color32::from_rgb(178, 148, 187),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Note {
    pub id: u32,
    pub pitch: u8,
    pub start: f64,
    pub length: f64,
    pub velocity: f32,
}

impl Note {
    pub fn new(pitch: u8, start: f64, length: f64, velocity: f32) -> Self {
        Self {
            id: 0,
            pitch,
            start,
            length,
            velocity,
        }
    }
    pub fn end(&self) -> f64 {
        self.start + self.length
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Take {
    pub id: u32,
    pub notes: Vec<Note>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CompSegment {
    pub start: f64,
    pub end: f64,
    pub take: u32,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct MidiData {
    pub notes: Vec<Note>,
    pub takes: Vec<Take>,
    pub comp: Vec<CompSegment>,
}

pub fn fresh_note_id(notes: &[Note]) -> u32 {
    notes.iter().map(|n| n.id).max().map_or(1, |m| m + 1)
}

impl MidiData {
    pub fn add(&mut self, mut note: Note) -> u32 {
        note.id = fresh_note_id(&self.notes);
        let id = note.id;
        self.notes.push(note);
        id
    }

    pub fn next_take_id(&self) -> u32 {
        self.takes.iter().map(|t| t.id).max().map_or(1, |m| m + 1)
    }

    #[cfg(test)]
    pub fn take_at(&self, beat: f64) -> Option<u32> {
        self.comp.iter().find(|s| beat >= s.start && beat < s.end).map(|s| s.take)
    }

    pub fn comp_range(&mut self, take: u32, start: f64, end: f64) {
        if end <= start + 1e-9 || !self.takes.iter().any(|t| t.id == take) {
            return;
        }
        let mut segments = Vec::new();
        for s in &self.comp {
            if s.end <= start || s.start >= end {
                segments.push(*s);
                continue;
            }
            if s.start < start {
                segments.push(CompSegment { end: start, ..*s });
            }
            if s.end > end {
                segments.push(CompSegment { start: end, ..*s });
            }
        }
        segments.push(CompSegment { start, end, take });
        segments.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut merged: Vec<CompSegment> = Vec::new();
        for s in segments {
            match merged.last_mut() {
                Some(last) if last.take == s.take && (last.end - s.start).abs() < 1e-9 => last.end = s.end,
                _ => merged.push(s),
            }
        }
        let region = merged.iter().copied().find(|s| s.take == take && s.start <= start + 1e-9 && s.end >= end - 1e-9).unwrap_or(CompSegment { start, end, take });
        self.comp = merged;
        self.replace_range(take, region.start, region.end);
    }

    fn replace_range(&mut self, take: u32, start: f64, end: f64) {
        let mut kept = Vec::new();
        for n in self.notes.drain(..) {
            if n.end() <= start + 1e-9 || n.start >= end - 1e-9 {
                kept.push(n);
                continue;
            }
            if n.start < start - 1e-9 {
                kept.push(Note { length: start - n.start, ..n.clone() });
            }
            if n.end() > end + 1e-9 {
                kept.push(Note { id: 0, start: end, length: n.end() - end, ..n });
            }
        }
        let Some(source) = self.takes.iter().find(|t| t.id == take) else { return };
        for n in &source.notes {
            let (a, b) = (n.start.max(start), n.end().min(end));
            if b - a > 1e-6 {
                kept.push(Note { id: 0, start: a, length: b - a, ..n.clone() });
            }
        }
        kept.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.pitch.cmp(&b.pitch)));
        let mut used: std::collections::HashSet<u32> = std::collections::HashSet::new();
        let mut next = kept.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        for n in &mut kept {
            if n.id == 0 || !used.insert(n.id) {
                n.id = next;
                next += 1;
                used.insert(n.id);
            }
        }
        self.notes = kept;
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct MediaRef {
    pub path: Option<PathBuf>,
    pub id: Option<String>,
    pub gain: f32,
    pub stretch: StretchMode,
    pub picture: PictureMode,
    pub markers: Vec<WarpMarker>,
}

impl Default for MediaRef {
    fn default() -> Self {
        Self {
            path: None,
            id: None,
            gain: 1.0,
            stretch: StretchMode::Off,
            picture: PictureMode::Hold,
            markers: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PictureMode {
    Hold,
    Blend,
    Flow,
}

impl PictureMode {
    pub const ALL: [PictureMode; 3] = [PictureMode::Hold, PictureMode::Blend, PictureMode::Flow];

    pub fn key(self) -> &'static str {
        match self {
            PictureMode::Hold => "hold",
            PictureMode::Blend => "blend",
            PictureMode::Flow => "flow",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PictureMode::Hold => "Hold",
            PictureMode::Blend => "Blend",
            PictureMode::Flow => "Flow",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == key)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum StretchMode {
    Off,
    Repitch,
    Beats,
    Stretch,
    Tonal,
}

impl StretchMode {
    pub const ALL: [StretchMode; 5] = [
        StretchMode::Off,
        StretchMode::Repitch,
        StretchMode::Beats,
        StretchMode::Stretch,
        StretchMode::Tonal,
    ];

    pub fn key(self) -> &'static str {
        match self {
            StretchMode::Off => "off",
            StretchMode::Repitch => "repitch",
            StretchMode::Beats => "beats",
            StretchMode::Stretch => "stretch",
            StretchMode::Tonal => "tonal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StretchMode::Off => "Off",
            StretchMode::Repitch => "Repitch",
            StretchMode::Beats => "Beats",
            StretchMode::Stretch => "Stretch",
            StretchMode::Tonal => "Tonal",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == key)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct WarpMarker {
    pub id: u32,
    pub beat: f64,
    pub source: f64,
}

fn segment(markers: &[WarpMarker], i: usize) -> (f64, f64, f64) {
    let (a, b) = (markers[i], markers[i + 1]);
    let slope = (b.source - a.source) / (b.beat - a.beat).max(1e-9);
    (a.beat, a.source, slope)
}

pub fn warp_source(markers: &[WarpMarker], beat: f64, seconds_per_beat: f64) -> f64 {
    if markers.len() < 2 {
        let base = markers.first().map_or((0.0, 0.0), |m| (m.beat, m.source));
        return base.1 + (beat - base.0) * seconds_per_beat;
    }
    let i = markers.partition_point(|m| m.beat <= beat).saturating_sub(1).min(markers.len() - 2);
    let (b0, s0, slope) = segment(markers, i);
    s0 + (beat - b0) * slope
}

pub fn warp_beat(markers: &[WarpMarker], source: f64, seconds_per_beat: f64) -> f64 {
    if markers.len() < 2 {
        let base = markers.first().map_or((0.0, 0.0), |m| (m.beat, m.source));
        return base.0 + (source - base.1) / seconds_per_beat.max(1e-9);
    }
    let i = markers.partition_point(|m| m.source <= source).saturating_sub(1).min(markers.len() - 2);
    let (b0, s0, slope) = segment(markers, i);
    b0 + (source - s0) / slope.max(1e-12)
}

impl MediaRef {
    pub fn set_path(&mut self, path: PathBuf) {
        self.id = Some(crate::media_store::id_for(&path));
        self.path = Some(path);
    }

    pub fn warped(&self) -> bool {
        self.stretch != StretchMode::Off && self.markers.len() >= 2
    }

    pub fn source_at(&self, beat: f64, seconds_per_beat: f64) -> f64 {
        if self.warped() {
            warp_source(&self.markers, beat, seconds_per_beat)
        } else {
            beat * seconds_per_beat
        }
    }

    pub fn beat_at(&self, source: f64, seconds_per_beat: f64) -> f64 {
        if self.warped() {
            warp_beat(&self.markers, source, seconds_per_beat)
        } else {
            source / seconds_per_beat
        }
    }

    pub fn next_marker_id(&self) -> u32 {
        self.markers.iter().map(|m| m.id).max().map_or(1, |m| m + 1)
    }

    pub fn ensure_markers(&mut self, length: f64, seconds_per_beat: f64) {
        if self.markers.len() >= 2 {
            return;
        }
        let end = length.max(1e-3);
        self.markers = vec![
            WarpMarker { id: 1, beat: 0.0, source: 0.0 },
            WarpMarker { id: 2, beat: end, source: end * seconds_per_beat },
        ];
    }

    pub fn add_marker(&mut self, beat: f64, seconds_per_beat: f64) -> Option<u32> {
        if self.markers.iter().any(|m| (m.beat - beat).abs() < 1e-6) {
            return None;
        }
        let source = self.source_at(beat, seconds_per_beat);
        let id = self.next_marker_id();
        let at = self.markers.partition_point(|m| m.beat < beat);
        self.markers.insert(at, WarpMarker { id, beat, source });
        Some(id)
    }

    pub fn enable_warp(&mut self, length: f64, seconds_per_beat: f64) {
        if self.stretch == StretchMode::Off {
            self.stretch = StretchMode::Stretch;
        }
        self.ensure_markers(length, seconds_per_beat);
    }

    pub fn quantize_target(&self, source: f64, grid: f64, strength: f64, seconds_per_beat: f64, origin: f64) -> f64 {
        let beat = self.beat_at(source, seconds_per_beat);
        let target = if grid > 0.0 { ((origin + beat) / grid).round() * grid - origin } else { beat };
        beat + (target - beat) * strength.clamp(0.0, 1.0)
    }

    pub fn quantize(&mut self, transients: &[f64], length: f64, grid: f64, strength: f64, seconds_per_beat: f64, origin: f64) -> usize {
        self.enable_warp(length, seconds_per_beat);
        let first = self.markers[0];
        let last = *self.markers.last().unwrap();
        let mut placed: Vec<WarpMarker> = vec![first];
        for &t in transients {
            if t <= first.source + 1e-4 || t >= last.source - 1e-4 {
                continue;
            }
            let new_beat = self.quantize_target(t, grid, strength, seconds_per_beat, origin);
            let prev = placed.last().unwrap();
            if new_beat <= prev.beat + 1e-3 || new_beat >= last.beat - 1e-3 {
                continue;
            }
            placed.push(WarpMarker { id: 0, beat: new_beat, source: t });
        }
        placed.push(last);
        let count = placed.len() - 2;
        let mut next = self.next_marker_id();
        for m in placed.iter_mut().filter(|m| m.id == 0) {
            m.id = next;
            next += 1;
        }
        self.markers = placed;
        count
    }

    pub fn beat_targets(beats: &[f64], downbeat: Option<usize>, bpm: f64, beats_per_bar: u32, origin: f64) -> Vec<f64> {
        let Some(&first) = beats.first() else { return Vec::new() };
        let bpb = beats_per_bar.max(1) as i64;
        let natural = origin + first * bpm / 60.0;
        let base = natural.round() as i64;
        let start = (base - bpb..=base + bpb)
            .filter(|t| downbeat.is_none_or(|d| (t + d as i64).rem_euclid(bpb) == 0))
            .min_by(|a, b| (*a as f64 - natural).abs().total_cmp(&(*b as f64 - natural).abs()))
            .unwrap_or(base);
        (0..beats.len()).map(|k| (start + k as i64) as f64 - origin).collect()
    }

    pub fn warp_to_beats(&mut self, beats: &[f64], downbeat: Option<usize>, bpm: f64, beats_per_bar: u32, origin: f64) {
        let targets = Self::beat_targets(beats, downbeat, bpm, beats_per_bar, origin);
        self.markers = beats
            .iter()
            .zip(targets)
            .enumerate()
            .map(|(k, (&source, beat))| WarpMarker { id: k as u32 + 1, beat, source })
            .collect();
        if self.stretch == StretchMode::Off {
            self.stretch = StretchMode::Stretch;
        }
    }

    pub fn move_marker(&mut self, id: u32, beat: f64) {
        let Some(i) = self.markers.iter().position(|m| m.id == id) else { return };
        let lo = if i > 0 { self.markers[i - 1].beat + 1e-3 } else { f64::MIN };
        let hi = self.markers.get(i + 1).map_or(f64::MAX, |m| m.beat - 1e-3);
        self.markers[i].beat = beat.clamp(lo, hi.max(lo));
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum ClipContent {
    Midi(MidiData),
    Audio(MediaRef),
    Video(MediaRef),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Clip {
    pub id: Uid,
    pub name: String,
    pub color: Option<Color32>,
    pub start: f64,
    pub length: f64,
    pub offset: f64,
    pub muted: bool,
    pub content: ClipContent,
    pub loop_region: Option<(f64, f64)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Piece {
    pub start: f64,
    pub end: f64,
    pub content: f64,
}

impl Clip {
    pub fn new(id: Uid, name: String, kind: ClipKind, start: f64, length: f64) -> Self {
        let content = match kind {
            ClipKind::Midi => ClipContent::Midi(MidiData::default()),
            ClipKind::Audio => ClipContent::Audio(MediaRef::default()),
            ClipKind::Video => ClipContent::Video(MediaRef::default()),
        };
        Self {
            id,
            name,
            color: None,
            start,
            length,
            offset: 0.0,
            muted: false,
            content,
            loop_region: None,
        }
    }

    pub fn active_loop(&self) -> Option<(f64, f64)> {
        self.loop_region.filter(|(a, b)| b - a > 1e-6)
    }

    pub fn retime(&mut self, seconds_per_beat: f64, change: impl FnOnce(&mut MediaRef, f64)) {
        let origin = self.start - self.offset;
        let (offset, length, region) = (self.offset, self.length, self.loop_region);
        let (ClipContent::Audio(m) | ClipContent::Video(m)) = &mut self.content else { return };
        let window = (m.source_at(offset, seconds_per_beat), m.source_at(offset + length, seconds_per_beat));
        let looped = region.map(|(a, b)| (m.source_at(a, seconds_per_beat), m.source_at(b, seconds_per_beat)));
        change(m, origin);
        let from = m.beat_at(window.0, seconds_per_beat);
        let to = m.beat_at(window.1, seconds_per_beat);
        let looped = looped.map(|(a, b)| (m.beat_at(a, seconds_per_beat), m.beat_at(b, seconds_per_beat)));
        self.start = (origin + from).max(0.0);
        self.offset = self.start - origin;
        self.length = (to - self.offset).max(1.0 / 32.0);
        self.loop_region = looped;
    }

    pub fn content_at(&self, t: f64) -> f64 {
        let c = self.offset + t;
        match self.active_loop() {
            Some((a, b)) => a + (c - a).rem_euclid(b - a),
            None => c,
        }
    }

    pub fn pieces(&self) -> Vec<Piece> {
        let Some((a, b)) = self.active_loop() else {
            return vec![Piece { start: self.start, end: self.end(), content: self.offset }];
        };
        let mut out = Vec::new();
        let mut t = 0.0;
        while t < self.length - 1e-9 && out.len() < 4096 {
            let mut c = self.content_at(t);
            if b - c < 1e-9 {
                c = a;
            }
            let len = (b - c).min(self.length - t);
            out.push(Piece { start: self.start + t, end: self.start + t + len, content: c });
            t += len;
        }
        out
    }

    pub fn project_beat(&self, content: f64, near: f64) -> f64 {
        self.pieces()
            .iter()
            .filter(|p| content >= p.content - 1e-9 && content <= p.content + (p.end - p.start) + 1e-9)
            .map(|p| p.start + content - p.content)
            .min_by(|a, b| (a - near).abs().total_cmp(&(b - near).abs()))
            .unwrap_or(self.start + content - self.offset)
    }

    pub fn end(&self) -> f64 {
        self.start + self.length
    }

    pub fn tint(&self, track: Color32) -> Color32 {
        self.color.unwrap_or(track)
    }

    pub fn kind(&self) -> ClipKind {
        match self.content {
            ClipContent::Midi(_) => ClipKind::Midi,
            ClipContent::Audio(_) => ClipKind::Audio,
            ClipContent::Video(_) => ClipKind::Video,
        }
    }

    pub fn allows_negative_offset(&self) -> bool {
        matches!(self.content, ClipContent::Midi(_)) || self.active_loop().is_some()
    }

    pub fn trimmed(&self, start: f64, end: f64) -> Option<Clip> {
        let s = start.max(self.start);
        let e = end.min(self.end());
        if e - s <= 1e-9 {
            return None;
        }
        let mut clip = self.clone();
        clip.offset += s - self.start;
        clip.start = s;
        clip.length = e - s;
        Some(clip)
    }
}

pub fn split_note(notes: &mut Vec<Note>, index: usize, beat: f64) -> Option<u32> {
    let note = notes.get(index)?.clone();
    if beat <= note.start + 1e-9 || beat >= note.end() - 1e-9 {
        return None;
    }
    notes[index].length = beat - note.start;
    let mut right = note.clone();
    right.start = beat;
    right.length = note.end() - beat;
    right.id = fresh_note_id(notes);
    let id = right.id;
    notes.push(right);
    Some(id)
}
