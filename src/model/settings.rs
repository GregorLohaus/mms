use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub browser_roots: Vec<PathBuf>,
    pub preview_autoplay: bool,
    pub preview_volume: f32,
    pub audio_export: AudioExport,
    pub video_quality: u32,
    pub auto_warp: bool,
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
            browser_roots: Vec::new(),
            preview_autoplay: true,
            preview_volume: -6.0,
            audio_export: AudioExport::Wav,
            video_quality: 20,
            auto_warp: true,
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
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let found: Vec<PathBuf> = ["Music", "Videos"].iter().map(|d| home.join(d)).filter(|p| p.is_dir()).collect();
    if found.is_empty() { vec![home] } else { found }
}
