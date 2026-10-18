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
        DeviceKind::Instrument,
        DeviceKind::NoteFx,
        DeviceKind::AudioFx,
        DeviceKind::VideoFx,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Instrument => "Instruments",
            DeviceKind::NoteFx => "Note FX",
            DeviceKind::AudioFx => "Audio FX",
            DeviceKind::VideoFx => "Video FX",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Param {
    pub name: String,
    pub value: f32,
    pub default: f32,
    pub min: f32,
    pub max: f32,
    pub unit: &'static str,
}

impl Param {
    pub fn new(name: &str, min: f32, max: f32, default: f32, unit: &'static str) -> Self {
        let normalized = ((default - min) / (max - min)).clamp(0.0, 1.0);
        Self {
            name: name.into(),
            value: normalized,
            default: normalized,
            min,
            max,
            unit,
        }
    }

    pub fn denormalize(&self, value: f32) -> f32 {
        self.min + value * (self.max - self.min)
    }

    pub fn format(&self, value: f32) -> String {
        let v = self.denormalize(value);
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

#[derive(Clone, PartialEq, Debug)]
pub struct Device {
    pub id: Uid,
    pub name: String,
    pub kind: DeviceKind,
    pub enabled: bool,
    pub params: Vec<Param>,
}

impl Device {
    pub fn catalog(kind: DeviceKind) -> &'static [&'static str] {
        match kind {
            DeviceKind::Instrument => &["Polysynth", "Sampler"],
            DeviceKind::NoteFx => &["Arpeggiator", "Transpose"],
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
                    Param::new("Cutoff", 20.0, 20000.0, 4000.0, "Hz"),
                    Param::new("Resonance", 0.0, 100.0, 20.0, "%"),
                    Param::new("Attack", 0.0, 2000.0, 5.0, "ms"),
                    Param::new("Release", 0.0, 4000.0, 300.0, "ms"),
                ],
            ),
            "Sampler" => (
                DeviceKind::Instrument,
                vec![
                    Param::new("Pitch", -24.0, 24.0, 0.0, "st"),
                    Param::new("Start", 0.0, 100.0, 0.0, "%"),
                    Param::new("Attack", 0.0, 2000.0, 0.0, "ms"),
                    Param::new("Release", 0.0, 4000.0, 100.0, "ms"),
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
                    Param::new("Attack", 0.1, 100.0, 10.0, "ms"),
                    Param::new("Release", 10.0, 1000.0, 100.0, "ms"),
                    Param::new("Makeup", 0.0, 24.0, 0.0, "dB"),
                ],
            ),
            "Delay" => (
                DeviceKind::AudioFx,
                vec![
                    Param::new("Time", 1.0, 2000.0, 375.0, "ms"),
                    Param::new("Feedback", 0.0, 100.0, 35.0, "%"),
                    Param::new("Mix", 0.0, 100.0, 25.0, "%"),
                ],
            ),
            "Reverb" => (
                DeviceKind::AudioFx,
                vec![
                    Param::new("Size", 0.0, 100.0, 50.0, "%"),
                    Param::new("Decay", 0.1, 20.0, 2.5, "s"),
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
        })
    }
}
