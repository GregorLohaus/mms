use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use midir::{Ignore, MidiInput, MidiInputConnection};

use crate::audio::{LiveEvent, LiveSender};

const RESCAN: Duration = Duration::from_millis(1500);

pub struct Port {
    pub name: String,
    pub enabled: bool,
    pub connected: bool,
}

pub struct MidiInputs {
    sender: LiveSender,
    connections: Vec<(String, MidiInputConnection<()>)>,
    disabled: HashSet<String>,
    last_scan: Option<Instant>,
    pub ports: Vec<Port>,
    pub error: Option<String>,
    activity: Arc<AtomicU64>,
    waker: crate::plugin::Waker,
    /// Whether member channels carry per-note expression (MPE) or everything is folded onto one.
    mpe: Arc<AtomicBool>,
}

fn display_name(raw: &str) -> String {
    let trimmed = match raw.rsplit_once(' ') {
        Some((head, tail)) if tail.contains(':') && tail.chars().all(|c| c.is_ascii_digit() || c == ':') => head,
        _ => raw,
    };
    match trimmed.split_once(':') {
        Some((client, port)) if port.starts_with(client) => port.trim().to_string(),
        _ => trimmed.trim().to_string(),
    }
}

impl MidiInputs {
    pub fn new(sender: LiveSender, waker: crate::plugin::Waker) -> Self {
        Self {
            sender,
            connections: Vec::new(),
            disabled: HashSet::from(["Midi Through Port-0".to_string()]),
            last_scan: None,
            ports: Vec::new(),
            error: None,
            activity: Arc::new(AtomicU64::new(0)),
            waker,
            mpe: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn mpe(&self) -> bool {
        self.mpe.load(Ordering::Relaxed)
    }

    pub fn set_mpe(&self, on: bool) {
        self.mpe.store(on, Ordering::Relaxed);
    }

    pub fn activity(&self) -> u64 {
        self.activity.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&mut self, name: &str, enabled: bool) {
        if enabled {
            self.disabled.remove(name);
        } else {
            self.disabled.insert(name.to_string());
        }
        self.last_scan = None;
        self.poll();
    }

    pub fn poll(&mut self) {
        if self.last_scan.is_some_and(|t| t.elapsed() < RESCAN) {
            return;
        }
        self.last_scan = Some(Instant::now());
        let probe = match MidiInput::new("mms") {
            Ok(m) => m,
            Err(e) => {
                self.error = Some(e.to_string());
                return;
            }
        };
        let available: Vec<(String, midir::MidiInputPort)> = probe
            .ports()
            .into_iter()
            .filter_map(|p| probe.port_name(&p).ok().map(|n| (display_name(&n), p)))
            .collect();
        self.connections
            .retain(|(name, _)| available.iter().any(|(n, _)| n == name) && !self.disabled.contains(name));
        self.error = None;
        for (name, port) in &available {
            if self.disabled.contains(name) || self.connections.iter().any(|(n, _)| n == name) {
                continue;
            }
            let mut input = match MidiInput::new("mms") {
                Ok(m) => m,
                Err(e) => {
                    self.error = Some(e.to_string());
                    continue;
                }
            };
            input.ignore(Ignore::All);
            let sender = self.sender.clone();
            let activity = self.activity.clone();
            let waker = self.waker.clone();
            let mpe = self.mpe.clone();
            match input.connect(
                port,
                "mms input",
                move |_, message, _| {
                    if let Some(event) = LiveEvent::parse(message) {
                        sender.send(if mpe.load(Ordering::Relaxed) { event } else { event.omni() });
                        activity.fetch_add(1, Ordering::Relaxed);
                        waker();
                    }
                },
                (),
            ) {
                Ok(connection) => self.connections.push((name.clone(), connection)),
                Err(e) => self.error = Some(format!("{name}: {e}")),
            }
        }
        self.ports = available
            .iter()
            .map(|(name, _)| Port {
                name: name.clone(),
                enabled: !self.disabled.contains(name),
                connected: self.connections.iter().any(|(n, _)| n == name),
            })
            .collect();
    }

    pub fn send(&self, event: LiveEvent) -> bool {
        self.sender.send(if self.mpe.load(Ordering::Relaxed) { event } else { event.omni() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_names_drop_alsa_numbers() {
        assert_eq!(display_name("MPKmini2:MPKmini2 MIDI 1 32:0"), "MPKmini2 MIDI 1");
        assert_eq!(display_name("Midi Through:Midi Through Port-0 14:0"), "Midi Through Port-0");
        assert_eq!(display_name("Komplete Audio 6 MK2:Komplete Audio 6 MK2 MIDI 1 16:0"), "Komplete Audio 6 MK2 MIDI 1");
        assert_eq!(display_name("Some Port"), "Some Port");
    }

    #[test]
    fn parses_channel_messages() {
        assert_eq!(LiveEvent::parse(&[0x91, 60, 100]), Some(LiveEvent::Note { channel: 1, pitch: 60, velocity: 100.0 / 127.0 }));
        assert_eq!(LiveEvent::parse(&[0x90, 60, 0]), Some(LiveEvent::Note { channel: 0, pitch: 60, velocity: 0.0 }));
        assert_eq!(LiveEvent::parse(&[0x80, 61, 40]), Some(LiveEvent::Note { channel: 0, pitch: 61, velocity: 0.0 }));
        assert_eq!(LiveEvent::parse(&[0xB0, 64, 127]), Some(LiveEvent::Control { channel: 0, controller: 64, value: 127 }));
        assert_eq!(LiveEvent::parse(&[0xE3, 0, 64]), Some(LiveEvent::Bend { channel: 3, value: 8192 }));
        assert_eq!(LiveEvent::parse(&[0xD2, 90]), Some(LiveEvent::Pressure { channel: 2, value: 90 }));
        assert_eq!(LiveEvent::parse(&[0xF8]), None);
        assert_eq!(LiveEvent::Bend { channel: 0, value: 8192 }.message(), [0xE0, 0, 64]);
        assert_eq!(LiveEvent::parse(&[0x95, 60, 100]).unwrap().omni().message(), [0x90, 60, 100]);
    }
}
