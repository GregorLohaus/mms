use std::path::PathBuf;
use std::sync::Arc;

use super::Uid;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum DeviceKind {
    Instrument,
    NoteFx,
    AudioFx,
    VideoFx,
}

impl DeviceKind {
    pub const ALL: [DeviceKind; 4] = [
        DeviceKind::NoteFx,
        DeviceKind::Instrument,
        DeviceKind::AudioFx,
        DeviceKind::VideoFx,
    ];

    pub fn key(self) -> &'static str {
        match self {
            DeviceKind::Instrument => "instrument",
            DeviceKind::NoteFx => "note-fx",
            DeviceKind::AudioFx => "audio-fx",
            DeviceKind::VideoFx => "video-fx",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Instrument => "Instruments",
            DeviceKind::NoteFx => "Note FX",
            DeviceKind::AudioFx => "Audio FX",
            DeviceKind::VideoFx => "Video FX",
        }
    }
}

pub const QUANTIZE_GRIDS: [&str; 9] = ["1/1", "1/2", "1/4", "1/8", "1/16", "1/32", "1/4T", "1/8T", "1/16T"];

pub fn quantize_grid(index: f32) -> f64 {
    const BEATS: [f64; 9] = [4.0, 2.0, 1.0, 0.5, 0.25, 0.125, 2.0 / 3.0, 1.0 / 3.0, 1.0 / 6.0];
    BEATS[(index.round().max(0.0) as usize).min(BEATS.len() - 1)]
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Curve {
    Linear,
    Square,
    Log,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Param {
    pub id: u32,
    pub name: String,
    pub value: f32,
    pub default: f32,
    pub min: f32,
    pub max: f32,
    pub unit: &'static str,
    pub curve: Curve,
    pub labels: Arc<[String]>,
}

impl Param {
    pub fn new(name: &str, min: f32, max: f32, default: f32, unit: &'static str) -> Self {
        Self::with_curve(name, min, max, default, unit, Curve::Linear)
    }

    pub fn with_curve(
        name: &str,
        min: f32,
        max: f32,
        default: f32,
        unit: &'static str,
        curve: Curve,
    ) -> Self {
        let mut param = Self {
            id: 0,
            name: name.into(),
            value: 0.0,
            default: 0.0,
            min,
            max,
            unit,
            curve,
            labels: Arc::from(Vec::new()),
        };
        param.default = param.normalize(default);
        param.value = param.default;
        param
    }

    pub fn choice<S: AsRef<str>>(name: &str, labels: &[S], default: usize) -> Self {
        let mut param = Self::new(name, 0.0, labels.len().saturating_sub(1) as f32, default as f32, "");
        param.labels = labels.iter().map(|l| l.as_ref().to_string()).collect();
        param
    }

    pub fn normalize(&self, value: f32) -> f32 {
        if self.max <= self.min || !value.is_finite() {
            return 0.0;
        }
        let linear = ((value - self.min) / (self.max - self.min)).clamp(0.0, 1.0);
        match self.curve {
            Curve::Linear => linear,
            Curve::Square => linear.sqrt(),
            Curve::Log => ((value / self.min).ln() / (self.max / self.min).ln()).clamp(0.0, 1.0),
        }
    }

    pub fn denormalize(&self, value: f32) -> f32 {
        match self.curve {
            Curve::Linear => self.min + value * (self.max - self.min),
            Curve::Square => self.min + value * value * (self.max - self.min),
            Curve::Log => self.min * (self.max / self.min).powf(value),
        }
    }

    pub fn format(&self, value: f32) -> String {
        let v = self.denormalize(value);
        if !self.labels.is_empty() {
            return self.labels[(v.round().max(0.0) as usize).min(self.labels.len() - 1)].clone();
        }
        let range = self.max - self.min;
        if range >= 1000.0 {
            format!("{v:.0} {}", self.unit)
        } else if range >= 20.0 {
            format!("{v:.1} {}", self.unit)
        } else {
            format!("{v:.2} {}", self.unit)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PluginFormat {
    Clap,
    Vst3,
    Ofx,
}

impl PluginFormat {
    pub fn label(self) -> &'static str {
        match self {
            PluginFormat::Clap => "CLAP",
            PluginFormat::Vst3 => "VST3",
            PluginFormat::Ofx => "OFX",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            PluginFormat::Clap => "clap",
            PluginFormat::Vst3 => "vst3",
            PluginFormat::Ofx => "ofx",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "clap" => Some(PluginFormat::Clap),
            "vst3" => Some(PluginFormat::Vst3),
            "ofx" => Some(PluginFormat::Ofx),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct PluginRef {
    pub format: PluginFormat,
    pub id: String,
    pub path: PathBuf,
    pub state: Option<Arc<[u8]>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Device {
    pub id: Uid,
    pub name: String,
    pub kind: DeviceKind,
    pub enabled: bool,
    pub params: Vec<Param>,
    pub plugin: Option<PluginRef>,
}

impl Device {
    pub fn catalog(kind: DeviceKind) -> &'static [&'static str] {
        match kind {
            DeviceKind::Instrument => &["Polysynth", "Drum Synth"],
            DeviceKind::NoteFx => &["Arpeggiator", "Key Filter", "Quantize", "Transpose"],
            DeviceKind::AudioFx => &["EQ", "Compressor", "Delay", "Reverb"],
            DeviceKind::VideoFx => &["Transform", "Color", "Blur"],
        }
    }

    pub fn create(name: &str, id: Uid) -> Option<Self> {
        let (kind, params) = match name {
            "Polysynth" => (
                DeviceKind::Instrument,
                vec![
                    Param::new("Osc Mix", 0.0, 100.0, 50.0, "%"),
                    Param::with_curve("Cutoff", 20.0, 20000.0, 2400.0, "Hz", Curve::Log),
                    Param::new("Resonance", 0.0, 100.0, 20.0, "%"),
                    Param::with_curve("Attack", 0.0, 2000.0, 5.0, "ms", Curve::Square),
                    Param::with_curve("Release", 0.0, 4000.0, 300.0, "ms", Curve::Square),
                ],
            ),
            "Drum Synth" => (
                DeviceKind::Instrument,
                vec![
                    Param::new("Tune", -12.0, 12.0, 0.0, "st"),
                    Param::new("Decay", 10.0, 200.0, 100.0, "%"),
                    Param::new("Tone", 0.0, 100.0, 50.0, "%"),
                    Param::new("Level", -24.0, 6.0, 0.0, "dB"),
                ],
            ),
            "Arpeggiator" => (
                DeviceKind::NoteFx,
                vec![
                    Param::new("Rate", 1.0, 32.0, 16.0, "th"),
                    Param::new("Gate", 0.0, 100.0, 50.0, "%"),
                    Param::new("Octaves", 1.0, 4.0, 1.0, ""),
                ],
            ),
            "Quantize" => (
                DeviceKind::NoteFx,
                vec![
                    Param::choice("Grid", &QUANTIZE_GRIDS, 4),
                    Param::new("Amount", 0.0, 100.0, 100.0, "%"),
                    Param::new("Length", 0.0, 100.0, 0.0, "%"),
                ],
            ),
            "Key Filter" => (
                DeviceKind::NoteFx,
                vec![Param::choice("Mode", &["Nearest", "Up", "Down", "Remove"], 0)],
            ),
            "Transpose" => (
                DeviceKind::NoteFx,
                vec![Param::new("Semitones", -24.0, 24.0, 0.0, "st")],
            ),
            "EQ" => (
                DeviceKind::AudioFx,
                vec![
                    Param::new("Low", -18.0, 18.0, 0.0, "dB"),
                    Param::new("Mid", -18.0, 18.0, 0.0, "dB"),
                    Param::new("High", -18.0, 18.0, 0.0, "dB"),
                    Param::new("Output", -24.0, 24.0, 0.0, "dB"),
                ],
            ),
            "Compressor" => (
                DeviceKind::AudioFx,
                vec![
                    Param::new("Threshold", -60.0, 0.0, -12.0, "dB"),
                    Param::new("Ratio", 1.0, 20.0, 4.0, ":1"),
                    Param::with_curve("Attack", 0.1, 100.0, 10.0, "ms", Curve::Log),
                    Param::with_curve("Release", 10.0, 1000.0, 100.0, "ms", Curve::Log),
                    Param::new("Makeup", 0.0, 24.0, 0.0, "dB"),
                ],
            ),
            "Delay" => (
                DeviceKind::AudioFx,
                vec![
                    Param::with_curve("Time", 1.0, 2000.0, 375.0, "ms", Curve::Log),
                    Param::new("Feedback", 0.0, 100.0, 35.0, "%"),
                    Param::new("Mix", 0.0, 100.0, 25.0, "%"),
                ],
            ),
            "Reverb" => (
                DeviceKind::AudioFx,
                vec![
                    Param::new("Size", 0.0, 100.0, 50.0, "%"),
                    Param::with_curve("Decay", 0.1, 20.0, 2.5, "s", Curve::Log),
                    Param::new("Damping", 0.0, 100.0, 40.0, "%"),
                    Param::new("Mix", 0.0, 100.0, 20.0, "%"),
                ],
            ),
            "Transform" => (
                DeviceKind::VideoFx,
                vec![
                    Param::new("X", -100.0, 100.0, 0.0, "%"),
                    Param::new("Y", -100.0, 100.0, 0.0, "%"),
                    Param::new("Scale", 0.0, 400.0, 100.0, "%"),
                    Param::new("Rotation", -180.0, 180.0, 0.0, "°"),
                    Param::new("Opacity", 0.0, 100.0, 100.0, "%"),
                ],
            ),
            "Color" => (
                DeviceKind::VideoFx,
                vec![
                    Param::new("Brightness", -100.0, 100.0, 0.0, "%"),
                    Param::new("Contrast", -100.0, 100.0, 0.0, "%"),
                    Param::new("Saturation", 0.0, 200.0, 100.0, "%"),
                    Param::new("Hue", -180.0, 180.0, 0.0, "°"),
                ],
            ),
            "Blur" => (
                DeviceKind::VideoFx,
                vec![Param::new("Radius", 0.0, 100.0, 0.0, "px")],
            ),
            _ => return None,
        };
        Some(Self {
            id,
            name: name.into(),
            kind,
            enabled: true,
            params,
            plugin: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_option_choices_stay_finite() {
        let p = Param::choice("Preset", &["Clean Slate"], 0);
        assert_eq!(p.value, 0.0);
        assert_eq!(p.denormalize(p.value), 0.0);
        assert_eq!(p.format(p.value), "Clean Slate");
    }
}
