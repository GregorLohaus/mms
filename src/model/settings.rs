use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioExport {
    Wav,
    Flac,
}

impl AudioExport {
    pub const ALL: [AudioExport; 2] = [AudioExport::Wav, AudioExport::Flac];

    pub fn key(self) -> &'static str {
        match self {
            AudioExport::Wav => "wav",
            AudioExport::Flac => "flac",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.key() == key)
    }
}

/// Settings that belong to a project and are part of its history. The app's own settings, shared
/// by every project, are in `crate::config`.
#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub metronome: bool,
    pub comping: bool,
    pub count_in: u32,
    pub input_quantize: bool,
    pub render_format: String,
    pub render_height: u32,
    pub render_fps: u32,
    pub render_loop: bool,
    pub render_tail: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            metronome: false,
            comping: true,
            count_in: 0,
            input_quantize: false,
            render_format: "mp4".into(),
            render_height: 1080,
            render_fps: 30,
            render_loop: false,
            render_tail: 2.0,
        }
    }
}

pub fn default_roots() -> Vec<PathBuf> {
    let Some(home) = crate::sandbox::user_home() else {
        return Vec::new();
    };
    let found: Vec<PathBuf> = ["Music", "Videos"].iter().map(|d| home.join(d)).filter(|p| p.is_dir()).collect();
    if found.is_empty() { vec![home] } else { found }
}
