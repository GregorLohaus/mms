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
    media: Option<crate::media_cache::MediaCache>,
    regions: HashSet<snapshot::RegionKey>,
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
            media: None,
            regions: HashSet::new(),
        }
    }

    fn sync(&mut self, project: &Project, looping: bool) {
        let snapshot = snapshot::build(project, looping, SR, &mut self.known, None, self.media.as_mut(), &mut self.regions);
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

fn capture(rig: &mut Rig, seconds: f32) -> Vec<f32> {
    let mut buf = vec![0f32; BLOCK * 2];
    let mut out = Vec::new();
    for _ in 0..(seconds * SR / BLOCK as f32) as usize {
        rig.renderer.process(&mut buf);
        out.extend(buf.chunks_exact(2).map(|f| f[0]));
    }
    out
}

fn crossings(signal: &[f32]) -> f32 {
    signal.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32 * SR / signal.len() as f32
}

fn rms(signal: &[f32]) -> f32 {
    (signal.iter().map(|x| x * x).sum::<f32>() / signal.len().max(1) as f32).sqrt()
}

fn audio_project(mode: crate::model::StretchMode, warp: Option<f64>, kind: crate::model::ClipKind) -> (Project, Rig) {
    use crate::model::{ClipContent, WarpMarker};
    let mut project = Project::empty();
    project.tempo = 120.0;
    let t = project.add_track("Audio");
    let path = std::path::PathBuf::from("/virtual/sine.wav");
    let mut clip = project.new_clip(kind, 2.0, 4.0);
    if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut clip.content {
        m.path = Some(path.clone());
        m.stretch = mode;
        if let Some(seconds) = warp {
            m.markers = vec![
                WarpMarker { id: 1, beat: 0.0, source: 0.0 },
                WarpMarker { id: 2, beat: 4.0, source: seconds },
            ];
        }
    }
    project.track_mut(t).unwrap().clips.push(clip);
    let mut rig = Rig::new();
    let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
    let n = (SR * 6.0) as usize;
    let sine: Vec<f32> = (0..n).map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / SR).sin() * 0.5).collect();
    media.insert_audio(&path, crate::audio_data::AudioBuffer::new(SR as u32, sine.clone(), sine));
    rig.media = Some(media);
    rig.sync(&project, false);
    rig.commands.push(Command::Play).ok();
    (project, rig)
}

#[test]
fn audio_clip_plays_only_inside_its_span() {
    let (_, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    let out = capture(&mut rig, 4.0);
    let s = |t: f32| (t * SR) as usize;
    assert!(rms(&out[..s(0.95)]) < 1e-6, "audio before clip start");
    let body = &out[s(1.1)..s(2.9)];
    assert!((crossings(body) - 440.0).abs() < 2.0, "{}", crossings(body));
    assert!(rms(body) > 0.3, "{}", rms(body));
    assert!(rms(&out[s(3.05)..]) < 1e-6, "audio after clip end");
}

#[test]
fn warped_clips_keep_or_change_pitch_by_mode() {
    use crate::model::StretchMode::*;
    for (mode, expected, kind) in [
        (Tonal, 440.0, crate::model::ClipKind::Audio),
        (Stretch, 440.0, crate::model::ClipKind::Audio),
        (Repitch, 220.0, crate::model::ClipKind::Audio),
        (Tonal, 440.0, crate::model::ClipKind::Video),
        (Repitch, 220.0, crate::model::ClipKind::Video),
    ] {
        let (_, mut rig) = audio_project(mode, Some(1.0), kind);
        let out = capture(&mut rig, 4.0);
        let body = &out[(1.3 * SR) as usize..(2.7 * SR) as usize];
        let f = crossings(body);
        assert!((f - expected).abs() < 4.0, "{kind:?} {mode:?}: {f} Hz");
        assert!(rms(body) > 0.2, "{mode:?}: rms {}", rms(body));
    }
}

#[test]
fn video_clip_audio_plays() {
    let (_, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Video);
    let out = capture(&mut rig, 3.0);
    assert!(rms(&out[(1.2 * SR) as usize..(2.8 * SR) as usize]) > 0.3);
}
