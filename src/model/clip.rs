use std::path::PathBuf;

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

    pub fn default_color(self) -> Color32 {
        match self {
            ClipKind::Midi => Color32::from_rgb(236, 160, 60),
            ClipKind::Audio => Color32::from_rgb(70, 160, 230),
            ClipKind::Video => Color32::from_rgb(176, 102, 226),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Note {
    pub pitch: u8,
    pub start: f64,
    pub length: f64,
    pub velocity: f32,
}

impl Note {
    pub fn new(pitch: u8, start: f64, length: f64, velocity: f32) -> Self {
        Self {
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

#[derive(Clone, PartialEq, Debug, Default)]
pub struct MidiData {
    pub notes: Vec<Note>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct MediaRef {
    pub path: Option<PathBuf>,
    pub gain: f32,
}

impl Default for MediaRef {
    fn default() -> Self {
        Self {
            path: None,
            gain: 1.0,
        }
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
    pub color: Color32,
    pub start: f64,
    pub length: f64,
    pub offset: f64,
    pub muted: bool,
    pub content: ClipContent,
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
            color: kind.default_color(),
            start,
            length,
            offset: 0.0,
            muted: false,
            content,
        }
    }

    pub fn end(&self) -> f64 {
        self.start + self.length
    }

    pub fn kind(&self) -> ClipKind {
        match self.content {
            ClipContent::Midi(_) => ClipKind::Midi,
            ClipContent::Audio(_) => ClipKind::Audio,
            ClipContent::Video(_) => ClipKind::Video,
        }
    }

    pub fn allows_negative_offset(&self) -> bool {
        matches!(self.content, ClipContent::Midi(_))
    }
}
