//! What a track takes its sound from beside its clips: the channels of the audio input it records and
//! monitors, or another track's sound (see `source`), and when it lets them through.

use super::AudioSource;

/// Which input a track records and monitors. Channels are counted from 0 here and from 1 where
/// they are shown. The choice is the project's, and each computer plays it from its own input.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum TrackInput {
    #[default]
    None,
    /// One channel of the input device, heard in the middle.
    Mono(u16),
    /// Two channels of the input device side by side, the first on the left.
    Stereo(u16),
    /// What the computer plays, from every program but mms.
    System,
    /// What another track plays, or what comes out of one of its devices.
    Source(AudioSource),
}

impl TrackInput {
    /// As saved and as agents say it: `none`, `3`, `3+4`, `system`, or a source's own key.
    pub fn key(self) -> String {
        match self {
            TrackInput::None => "none".into(),
            TrackInput::Mono(c) => format!("{}", c + 1),
            TrackInput::Stereo(c) => format!("{}+{}", c + 1, c + 2),
            TrackInput::System => "system".into(),
            TrackInput::Source(source) => source.key(),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let channel = |s: &str| s.trim().parse::<u16>().ok().filter(|n| *n >= 1).map(|n| n - 1);
        match key {
            "none" => Some(TrackInput::None),
            "system" => Some(TrackInput::System),
            _ => match key.split_once('+') {
                Some((a, b)) => {
                    let (a, b) = (channel(a)?, channel(b)?);
                    (b == a + 1).then_some(TrackInput::Stereo(a))
                }
                None => channel(key).map(TrackInput::Mono).or_else(|| AudioSource::from_key(key).map(TrackInput::Source)),
            },
        }
    }

    /// A source goes by names only its project knows: see `Project::source_names`.
    pub fn label(self) -> String {
        match self {
            TrackInput::None => "No Input".into(),
            TrackInput::System => "System Audio".into(),
            other => format!("In {}", other.key()),
        }
    }

    /// The channels of the input bus it takes, left and right (the same for one channel): the
    /// device's `device` channels come first, then the system's two.
    pub fn channels(self, device: usize) -> Option<(usize, usize)> {
        match self {
            TrackInput::None | TrackInput::Source(_) => None,
            TrackInput::Mono(c) => (usize::from(c) < device).then_some((c.into(), c.into())),
            TrackInput::Stereo(c) => (usize::from(c) + 1 < device).then_some((c.into(), usize::from(c) + 1)),
            TrackInput::System => Some((device, device + 1)),
        }
    }

    /// The choices for an input device with `channels` channels: none, each channel, each pair,
    /// and the system's sound where it can be had.
    pub fn choices(channels: u16, system: bool) -> Vec<TrackInput> {
        let mut out = vec![TrackInput::None];
        out.extend((0..channels).map(TrackInput::Mono));
        out.extend((0..channels.saturating_sub(1)).step_by(2).map(TrackInput::Stereo));
        if system {
            out.push(TrackInput::System);
        }
        out
    }
}

/// When a track lets its input through to be heard.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Monitor {
    /// While the track is armed, unless the song is playing without recording: then what the
    /// track has recorded plays instead.
    #[default]
    Auto,
    /// Always.
    In,
    Off,
}

impl Monitor {
    pub const ALL: [Monitor; 3] = [Monitor::Auto, Monitor::In, Monitor::Off];

    pub fn key(self) -> &'static str {
        match self {
            Monitor::Auto => "auto",
            Monitor::In => "in",
            Monitor::Off => "off",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Monitor::Auto => "Auto",
            Monitor::In => "In",
            Monitor::Off => "Off",
        }
    }

    /// Whether the input is heard: on an armed track or not, with the song playing and recording.
    pub fn hears(self, armed: bool, playing: bool, recording: bool) -> bool {
        match self {
            Monitor::Auto => armed && (!playing || recording),
            Monitor::In => true,
            Monitor::Off => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_are_named_from_one_and_read_back() {
        let all = TrackInput::choices(4, true);
        let keys: Vec<String> = all.iter().map(|i| i.key()).collect();
        assert_eq!(keys, ["none", "1", "2", "3", "4", "1+2", "3+4", "system"]);
        for i in all {
            assert_eq!(TrackInput::from_key(&i.key()), Some(i));
        }
        assert_eq!(TrackInput::from_key("2+3"), Some(TrackInput::Stereo(1)));
        assert_eq!(TrackInput::from_key("1+3"), None);
        assert_eq!(TrackInput::from_key("0"), None);
        assert_eq!(TrackInput::choices(1, false), [TrackInput::None, TrackInput::Mono(0)]);
        assert_eq!(TrackInput::Stereo(2).label(), "In 3+4");
        assert_eq!(TrackInput::System.channels(2), Some((2, 3)));
        assert_eq!(TrackInput::Stereo(1).channels(2), None, "a pair the device hasn't");
    }

    #[test]
    fn auto_monitoring_hears_an_armed_track_unless_it_plays_back() {
        let auto = Monitor::Auto;
        assert!(auto.hears(true, false, false), "armed and stopped");
        assert!(!auto.hears(true, true, false), "armed, playing back what was recorded");
        assert!(auto.hears(true, true, true), "armed and recording");
        assert!(!auto.hears(false, false, false) && !auto.hears(false, true, true), "not armed");
        assert!(Monitor::In.hears(false, true, false));
        assert!(!Monitor::Off.hears(true, false, true));
    }
}
