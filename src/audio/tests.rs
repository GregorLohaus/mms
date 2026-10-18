use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::render::Renderer;
use super::snapshot::{self, Snapshot};
use super::{Command, Meter, Shared};

use crate::model::{Device, Project, Uid};

const SR: f32 = 48000.0;
const BLOCK: usize = 512;

struct Rig {
    renderer: Renderer,
    commands: rtrb::Producer<Command>,
    garbage: rtrb::Consumer<Box<Snapshot>>,
    meters: rtrb::Consumer<Meter>,
    shared: Arc<Shared>,
    known: HashSet<Uid>,
}

impl Rig {
    fn new() -> Self {
        let shared = Arc::new(Shared::default());
        let (commands, commands_rx) = rtrb::RingBuffer::new(64);
        let (garbage_tx, garbage) = rtrb::RingBuffer::new(64);
        let (meters_tx, meters) = rtrb::RingBuffer::new(4096);
        let renderer = Renderer::new(SR, 2, commands_rx, garbage_tx, meters_tx, shared.clone());
        Self {
            renderer,
            commands,
            garbage,
            meters,
            shared,
            known: HashSet::new(),
        }
    }

    fn sync(&mut self, project: &Project, looping: bool) {
        let snapshot = snapshot::build(project, looping, SR, &mut self.known, None);
        assert!(self.commands.push(Command::Snapshot(snapshot)).is_ok());
    }

    fn run(&mut self, seconds: f32) -> (f32, f64) {
        let mut buf = vec![0f32; BLOCK * 2];
        let mut peak = 0f32;
        let mut energy = 0f64;
        for _ in 0..(seconds * SR / BLOCK as f32) as usize {
            self.renderer.process(&mut buf);
            for x in &buf {
                assert!(x.is_finite());
                peak = peak.max(x.abs());
                energy += (*x as f64) * (*x as f64);
            }
        }
        (peak, energy)
    }

    fn playhead(&self) -> f64 {
        f64::from_bits(self.shared.playhead.load(Ordering::Relaxed))
    }
}

#[test]
fn demo_project_produces_audio_and_advances() {
    let project = Project::demo();
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play).ok();
    let (peak, energy) = rig.run(4.0);
    assert!(peak > 0.01 && peak < 1.0, "peak {peak}");
    assert!(energy > 1.0, "energy {energy}");
    let rms = (energy / (4.0 * SR as f64 * 2.0)).sqrt();
    assert!(rms > 0.02 && rms < 0.5, "rms {rms}");
    let expected = 4.0 * project.tempo / 60.0;
    assert!((rig.playhead() - expected).abs() < 0.1, "playhead {} vs {expected}", rig.playhead());
    let mut metered = 0;
    while let Ok(m) = rig.meters.pop() {
        if m.peak[0] > 0.0 {
            metered += 1;
        }
    }
    assert!(metered > 0);
}

#[test]
fn stopped_transport_is_silent() {
    let mut rig = Rig::new();
    rig.sync(&Project::demo(), false);
    let (peak, _) = rig.run(0.5);
    assert_eq!(peak, 0.0);
    assert_eq!(rig.playhead(), 0.0);
}

#[test]
fn muted_tracks_are_silent() {
    let mut project = Project::demo();
    for t in &mut project.tracks {
        t.mute = true;
    }
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play).ok();
    rig.run(0.2);
    let (peak, _) = rig.run(2.0);
    assert!(peak < 1e-6, "peak {peak}");
}

#[test]
fn loop_wraps_playhead() {
    let mut project = Project::demo();
    project.loop_range = (0.0, 4.0);
    let mut rig = Rig::new();
    rig.sync(&project, true);
    rig.commands.push(Command::Play).ok();
    rig.run(5.0);
    assert!(rig.playhead() < 4.0, "playhead {}", rig.playhead());
}

#[test]
fn snapshots_migrate_processors_and_return_garbage() {
    let mut project = Project::demo();
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play).ok();
    rig.run(0.5);
    let id = project.new_id();
    project.tracks[1].devices.push(Device::create("Reverb", id).unwrap());
    for step in 0..20 {
        project.tracks[1].devices[0].params[1].value = step as f32 / 20.0;
        rig.sync(&project, false);
        let (peak, _) = rig.run(0.05);
        assert!(peak.is_finite());
    }
    project.tracks[1].devices.pop();
    rig.sync(&project, false);
    rig.run(0.2);
    let mut returned = 0;
    while rig.garbage.pop().is_ok() {
        returned += 1;
    }
    assert_eq!(returned, 22);
    let created = rig
        .known
        .iter()
        .filter(|id| project.tracks.iter().any(|t| t.devices.iter().any(|d| d.id == **id)))
        .count();
    assert_eq!(created, rig.known.len());
}

#[test]
fn seek_reports_sequence() {
    let mut rig = Rig::new();
    rig.sync(&Project::demo(), false);
    rig.commands.push(Command::Seek { beat: 12.0, seq: 7 }).ok();
    rig.run(0.05);
    assert_eq!(rig.shared.seq.load(Ordering::Acquire), 7);
    assert_eq!(rig.playhead(), 12.0);
}

#[test]
#[ignore]
fn bench_demo() {
    let project = Project::demo();
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play).ok();
    let mut buf = vec![0f32; BLOCK * 2];
    let blocks = (8.0 * SR / BLOCK as f32) as usize;
    let mut worst = 0f64;
    let start = std::time::Instant::now();
    for _ in 0..blocks {
        let t = std::time::Instant::now();
        rig.renderer.process(&mut buf);
        worst = worst.max(t.elapsed().as_secs_f64());
    }
    let total = start.elapsed().as_secs_f64();
    let budget = BLOCK as f64 / SR as f64;
    println!("avg load {:.1}% worst {:.1}%", total / blocks as f64 / budget * 100.0, worst / budget * 100.0);
}
