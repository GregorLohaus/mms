use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::render::Renderer;
use super::snapshot::{self, Snapshot};
use super::{Command, Meter, Shared};

use crate::model::{Device, Project, Uid};

mod master;
mod scripts;
mod sources;

const SR: f32 = 48000.0;
const BLOCK: usize = 512;

struct Rig {
    renderer: Renderer,
    commands: rtrb::Producer<Command>,
    garbage: rtrb::Consumer<Box<Snapshot>>,
    meters: rtrb::Consumer<Meter>,
    shared: Arc<Shared>,
    known: snapshot::Known,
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
            known: Default::default(),
            media: None,
            regions: HashSet::new(),
        }
    }

    fn sync(&mut self, project: &Project, looping: bool) {
        let snapshot = snapshot::build(project, looping, None, SR, &mut self.known, None, self.media.as_mut(), &mut self.regions);
        assert!(self.commands.push(Command::Snapshot(snapshot)).is_ok());
    }

    /// Hands over the project with `id` left out of what plays, as a plugin restarting is.
    fn sync_without(&mut self, project: &Project, id: Uid) {
        self.known.remove(&id);
        let mut snapshot = snapshot::build(project, false, None, SR, &mut self.known, None, self.media.as_mut(), &mut self.regions);
        self.known.remove(&id);
        let slot = snapshot.tracks.iter_mut().flat_map(|t| &mut t.devices).find(|d| d.id == id).unwrap();
        (slot.processor, slot.plays, slot.enabled) = (None, false, false);
        assert!(self.commands.push(Command::Snapshot(snapshot)).is_ok());
    }

    /// Like `sync`, with the mix made `latency` samples late as a plugin would make it.
    fn sync_late(&mut self, project: &Project, latency: u32) {
        let mut snapshot = snapshot::build(project, false, None, SR, &mut self.known, None, self.media.as_mut(), &mut self.regions);
        snapshot.latency = latency;
        snapshot.click = snapshot::DelayLine::new(latency as usize);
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

/// A plugin whose latency changes is activated again once the engine has let go of its processor. The
/// slot that stands in for it meanwhile took it over, and it never played again.
#[test]
fn a_plugin_restarting_has_its_processor_let_go_of() {
    let mut project = Project::empty();
    let track = project.add_track("Track");
    let id = project.new_id();
    project.track_mut(track).unwrap().insert_device(crate::model::Device::create("Polysynth", id).unwrap());
    let mut rig = Rig::new();
    let held = |s: &Snapshot| s.tracks.iter().flat_map(|t| &t.devices).any(|d| d.id == id && d.processor.is_some());
    rig.sync(&project, false);
    rig.run(0.05);
    while rig.garbage.pop().is_ok() {}
    // As long as it isn't restarting, it goes from each snapshot to the next.
    rig.sync(&project, false);
    rig.run(0.05);
    assert!(!held(&rig.garbage.pop().unwrap()), "one that plays on was let go of");
    rig.sync_without(&project, id);
    rig.run(0.05);
    assert!(held(&rig.garbage.pop().unwrap()), "the engine kept the processor of a plugin restarting");
}

#[test]
fn demo_project_produces_audio_and_advances() {
    let project = Project::demo();
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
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
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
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
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    rig.run(5.0);
    assert!(rig.playhead() < 4.0, "playhead {}", rig.playhead());
}

#[test]
fn snapshots_migrate_processors_and_return_garbage() {
    let mut project = Project::demo();
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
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
        .keys()
        .filter(|id| project.tracks.iter().chain([&project.master]).any(|t| t.devices.iter().any(|d| d.id == **id)))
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
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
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
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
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
fn an_inverted_track_sends_its_output_upside_down() {
    let (_, mut plain) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    let (mut project, mut flipped) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    project.tracks[0].invert = true;
    flipped.sync(&project, false);
    let (a, b) = (capture(&mut plain, 2.5), capture(&mut flipped, 2.5));
    let body = (1.2 * SR) as usize..(2.4 * SR) as usize;
    assert!(rms(&a[body.clone()]) > 0.3);
    assert!(a[body.clone()].iter().zip(&b[body]).all(|(x, y)| (x + y).abs() < 1e-4), "the same signal, the other way up");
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

/// Has the note of an `audio_project`'s clip, its file's one tone, sung `by` semitones higher, and
/// waits for what is played of it to be made.
fn sing_higher(project: &mut Project, rig: &mut Rig, by: f64) {
    use crate::model::ClipContent;
    let (ClipContent::Audio(m) | ClipContent::Video(m)) = &mut project.tracks[0].clips[0].content else { panic!() };
    let (path, media) = (m.path.clone().unwrap(), rig.media.as_mut().unwrap());
    let wait = |ready: &mut dyn FnMut(&mut crate::media_cache::MediaCache) -> bool, media: &mut crate::media_cache::MediaCache| {
        let started = std::time::Instant::now();
        while !ready(media) {
            assert!(started.elapsed().as_secs() < 60);
            std::thread::sleep(std::time::Duration::from_millis(5));
            media.poll_audio();
        }
    };
    wait(&mut |media| media.melody(&path).is_some(), media);
    let melody = media.melody(&path).unwrap();
    assert!(m.pitch.change(&melody.notes, &[1.0], |n| n.edit.shift = by));
    let edits = m.pitch.clone();
    media.retuned(&path, &edits);
    wait(&mut |media| !media.retuning(&path, &edits), media);
}

#[test]
fn a_clips_changed_notes_are_heard_however_it_is_played() {
    use crate::model::{ClipKind, StretchMode::*};
    let higher = 440.0 * 2f32.powf(3.0 / 12.0);
    for (mode, warp, expected, kind) in [
        (Off, None, higher, ClipKind::Audio),
        (Tonal, Some(1.0), higher, ClipKind::Audio),
        (Stretch, Some(1.0), higher, ClipKind::Audio),
        (Beats, Some(1.8), higher, ClipKind::Audio),
        (Repitch, Some(1.0), 0.5 * higher, ClipKind::Audio),
        (Tonal, Some(1.0), higher, ClipKind::Video),
    ] {
        for (reversed, sliced) in [(false, false), (true, false), (false, true)] {
            let (mut project, mut rig) = audio_project(mode, warp, kind);
            sing_higher(&mut project, &mut rig, 3.0);
            let clip = &mut project.tracks[0].clips[0];
            if reversed {
                clip.reverse_content(0.0, 4.0);
            }
            if sliced {
                assert!(clip.cut_slice(2.0));
            }
            rig.sync(&project, false);
            let out = capture(&mut rig, 4.0);
            let body = &out[(1.3 * SR) as usize..(1.9 * SR) as usize];
            let f = crossings(body);
            assert!((f - expected).abs() < 5.0, "{kind:?} {mode:?}, reversed {reversed}, sliced {sliced}: {f} Hz, not {expected}");
            assert!(rms(body) > 0.2 && rms(&out[..(0.95 * SR) as usize]) < 1e-6);
        }
    }
}

#[test]
fn a_clips_changed_notes_are_heard_looped_copied_at_another_tempo_and_from_the_launcher() {
    use crate::model::{ClipKind, StretchMode};
    let higher = 440.0 * 2f32.powf(3.0 / 12.0);
    let (mut project, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
    sing_higher(&mut project, &mut rig, 3.0);
    let part = |out: &[f32], a: f32, b: f32| crossings(&out[(a * SR) as usize..(b * SR) as usize]);
    // Round and round over a beat of it, at 90 bpm, with a copy right after.
    let mut looped = project.clone();
    looped.tempo = 90.0;
    let id = looped.tracks[0].clips[0].id;
    looped.tracks[0].clips[0].loop_region = Some((0.0, 1.0));
    assert_eq!(looped.duplicate_clips(&[id]).len(), 1);
    rig.sync(&looped, false);
    let out = capture(&mut rig, 6.6);
    for (a, b) in [(1.5, 3.8), (4.1, 6.4)] {
        let f = part(&out, a, b);
        assert!((f - higher).abs() < 5.0, "looped, from {a} s: {f} Hz");
    }
    // In a slot of the Clip Launcher, launched with nothing on the timeline.
    let track = project.tracks[0].id;
    let mut clip = project.tracks[0].clips.pop().unwrap();
    (clip.start, clip.length) = (0.0, 2.0);
    project.set_slot(track, 0, clip);
    let (mut launch, mut transport) = (crate::launch::Launch::default(), crate::session::Transport::default());
    transport.playing = true;
    launch.advance(&project, &mut transport);
    launch.launch(&project, &mut transport, track, 0);
    transport.playhead = 4.5;
    launch.advance(&project, &mut transport);
    let heard = crate::launch::heard(&project, &launch.heard_clips(&project, &transport), false);
    let mut fresh = Rig::new();
    fresh.media = rig.media.take();
    fresh.sync(&heard, false);
    fresh.commands.push(Command::Play { count_in: 0.0 }).ok();
    let f = part(&capture(&mut fresh, 4.0), 2.1, 3.9);
    assert!((f - higher).abs() < 5.0, "launched: {f} Hz");
}

#[test]
fn a_note_changed_and_changed_back_is_played_as_the_file_has_it() {
    let (mut project, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    let (_, mut plain) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    sing_higher(&mut project, &mut rig, 2.0);
    rig.sync(&project, false);
    // Played up to the middle of the clip, then changed back as it plays.
    let (changed, _) = (capture(&mut rig, 1.8), capture(&mut plain, 1.8));
    let crate::model::ClipContent::Audio(m) = &mut project.tracks[0].clips[0].content else { panic!() };
    m.pitch.clear();
    rig.sync(&project, false);
    let (back, own) = (capture(&mut rig, 1.0), capture(&mut plain, 1.0));
    assert!((crossings(&changed[(1.2 * SR) as usize..]) - 493.9).abs() < 5.0);
    assert!(back[2 * BLOCK..] == own[2 * BLOCK..], "bit for bit the file, soon after");
    // One goes into the other without a click: no step further than the tones' own.
    let across: Vec<f32> = changed[(1.7 * SR) as usize..].iter().chain(&back[..4800]).copied().collect();
    let steepest = 0.5 * std::f32::consts::TAU * 494.0 / SR * std::f32::consts::SQRT_2;
    assert!(super::measure::roughest(&across) < steepest, "{}", super::measure::roughest(&across));
}

#[test]
fn track_effects_process_clip_audio_and_the_instrument_together() {
    use crate::model::{ClipContent, ClipKind, Note};
    let (mut project, mut rig) = audio_project(crate::model::StretchMode::Off, None, ClipKind::Audio);
    let mut midi = project.new_clip(ClipKind::Midi, 0.0, 2.0);
    if let ClipContent::Midi(m) = &mut midi.content {
        m.add(Note::new(60, 0.0, 1.8, 0.9));
    }
    let synth = project.new_id();
    let eq = project.new_id();
    let track = &mut project.tracks[0];
    track.clips.push(midi);
    track.devices.push(Device::create("Polysynth", synth).unwrap());
    let mut device = Device::create("EQ", eq).unwrap();
    let output = crate::model::eq::OUTPUT;
    device.params[output].value = device.params[output].normalize(-24.0);
    track.devices.push(device);
    rig.sync(&project, false);
    let out = capture(&mut rig, 3.0);
    let s = |t: f32| (t * SR) as usize;
    let synth_part = rms(&out[s(0.1)..s(0.8)]);
    let audio_part = rms(&out[s(1.2)..s(2.8)]);
    assert!(synth_part > 1e-4, "instrument silent: {synth_part}");
    assert!(audio_part > 0.005 && audio_part < 0.05, "clip audio not through the track effects: {audio_part}");
}

#[test]
fn a_ducker_follows_its_sidechain_even_when_the_source_is_muted() {
    use crate::model::{ClipContent, ClipKind, Note, duck};
    let (mut project, mut rig) = audio_project(crate::model::StretchMode::Off, None, ClipKind::Audio);
    let kick = project.add_track("Kick");
    let mut beat = project.new_clip(ClipKind::Midi, 0.0, 8.0);
    if let ClipContent::Midi(m) = &mut beat.content {
        for b in 0..8 {
            m.add(Note::new(36, b as f64, 0.25, 1.0));
        }
    }
    let synth = project.new_id();
    let duck_id = project.new_id();
    {
        let t = project.track_mut(kick).unwrap();
        t.clips.push(beat);
        t.devices.push(Device::create("Drum Synth", synth).unwrap());
        t.mute = true;
    }
    let mut ducker = Device::create("Ducker", duck_id).unwrap();
    ducker.sidechain = Some(crate::model::AudioSource::Track(kick));
    ducker.params[duck::AMOUNT].value = 1.0;
    ducker.params[duck::LENGTH].value = ducker.params[duck::LENGTH].normalize(150.0);
    project.tracks[0].devices.push(ducker);
    let (tx, mut probes) = rtrb::RingBuffer::new(8192);
    rig.renderer.connect_probes(tx);
    rig.sync(&project, false);
    let out = capture(&mut rig, 2.2);
    let mut seen = Vec::new();
    while let Ok((id, p)) = probes.pop() {
        assert_eq!(id, duck_id);
        seen.push(p);
    }
    assert!(seen.len() > 1000, "{}", seen.len());
    assert!(seen.iter().any(|p| p.gain < 0.2) && seen.iter().any(|p| p.key > 0.1));
    rig.commands.push(Command::Pause).ok();
    // Stopped, it reports what it still hears for a moment, then falls quiet.
    rig.run(0.7);
    while probes.pop().is_ok() {}
    rig.run(0.5);
    assert!(probes.pop().is_err(), "no readings once stopped and quiet");
    let s = |t: f32| (t * SR) as usize;
    let ducked = rms(&out[s(1.505)..s(1.53)]);
    let open = rms(&out[s(1.85)..s(1.98)]);
    assert!(open > 0.3, "pad should recover between kicks: {open}");
    assert!(ducked < open * 0.35, "pad should duck after the kick: {ducked} vs {open}");
}

#[test]
fn a_ducker_follows_a_parallel_chain_on_another_track() {
    use crate::model::{AudioSource, Branch, ClipContent, ClipKind, Note, duck};
    let ducked_by = |output: usize, muted: bool| {
        let (mut project, mut rig) = audio_project(crate::model::StretchMode::Off, None, ClipKind::Audio);
        let drums = project.add_track("Drums");
        let mut beat = project.new_clip(ClipKind::Midi, 0.0, 8.0);
        if let ClipContent::Midi(m) = &mut beat.content {
            for b in 0..8 {
                m.add(Note::new(36, b as f64, 0.25, 1.0));
            }
        }
        let machine = project.new_id();
        let (kick_eq, snare_eq) = (project.new_id(), project.new_id());
        {
            let t = project.track_mut(drums).unwrap();
            t.clips.push(beat);
            let mut kit = Device::create("Drum Machine", machine).unwrap();
            kit.params[crate::model::drum_machine::MIX.mute(output)].value = if muted { 1.0 } else { 0.0 };
            t.devices.push(kit);
            // A chain on the kick's pad and on the snare's, so each output is rendered apart.
            for (id, out) in [(kick_eq, 0), (snare_eq, 2)] {
                let mut eq = Device::create("EQ", id).unwrap();
                eq.branch = Some(Branch { source: machine, output: out });
                t.devices.push(eq);
            }
            t.mute = true;
        }
        let mut ducker = Device::create("Ducker", project.new_id()).unwrap();
        ducker.sidechain = Some(AudioSource::Output(Branch { source: machine, output }));
        ducker.params[duck::AMOUNT].value = 1.0;
        ducker.params[duck::LENGTH].value = ducker.params[duck::LENGTH].normalize(150.0);
        project.tracks[0].devices.push(ducker);
        rig.sync(&project, false);
        let out = capture(&mut rig, 2.2);
        let s = |t: f32| (t * SR) as usize;
        rms(&out[s(1.505)..s(1.53)]) / rms(&out[s(1.85)..s(1.98)])
    };
    assert!(ducked_by(0, false) < 0.35, "the kick's chain ducks the pad: {}", ducked_by(0, false));
    assert!(ducked_by(0, true) < 0.35, "muted too, as a muted track does: {}", ducked_by(0, true));
    assert!(ducked_by(2, false) > 0.8, "the snare's, silent here, doesn't: {}", ducked_by(2, false));
}

#[test]
fn a_devices_outputs_are_muted_and_soloed_with_chains_on_them_or_none() {
    use crate::model::Branch;
    // How loud a note is through `name` after a Drum Machine, or that alone, with some of its switches on.
    let play = |name: &str, chained: bool, note: u8, on: &[usize]| {
        let mut project = Project::empty();
        let drums = project.add_track("Drums");
        let (machine, id, eq) = (project.new_id(), project.new_id(), project.new_id());
        let track = project.track_mut(drums).unwrap();
        if name != "Drum Machine" {
            track.devices.push(Device::create("Drum Machine", machine).unwrap());
        }
        let mut device = Device::create(name, id).unwrap();
        on.iter().for_each(|param| device.params[*param].value = 1.0);
        track.devices.push(device);
        if chained {
            track.insert_in_chain(Device::create("EQ", eq).unwrap(), Some(Branch { source: id, output: 0 }), 0);
        }
        let mut live = LiveRig::new(&project, Some(drums), false);
        // Soft, so that two layers of a kick stay under full scale.
        live.note(note, 0.25);
        rms(&capture(&mut live.rig, 0.2))
    };
    let near = |a: f32, b: f32, what: &str| assert!((a / b - 1.0).abs() < 0.02, "{what}: {a} against {b}");
    for chained in [false, true] {
        let mix = crate::model::drum_machine::MIX;
        let kick = play("Drum Machine", chained, 36, &[]);
        assert!(kick > 0.01);
        near(play("Drum Machine", chained, 36, &[mix.solo(0), mix.mute(6)]), kick, "the kick soloed");
        for (what, on) in [("muted", vec![mix.mute(0)]), ("another soloed", vec![mix.solo(6)]), ("muted and soloed", vec![mix.mute(0), mix.solo(0)])] {
            let left = play("Drum Machine", chained, 36, &on);
            assert!(left < 1e-5, "{what}, chained {chained}: {left}");
        }
        let mix = crate::model::layer::MIX;
        let both = play("Audio Layer", chained, 36, &[]);
        near(play("Audio Layer", chained, 36, &[mix.mute(1)]), both / 2.0, "one of two layers muted");
        near(play("Audio Layer", chained, 36, &[mix.solo(0)]), both / 2.0, "one of two layers soloed");
        near(play("Audio Layer", chained, 36, &[mix.solo(5)]), both, "one soloed that isn't there");
        // The hat is nearly all in the high of its three bands.
        let mix = crate::model::split::MIX;
        let hat = play("Band Split", chained, 42, &[]);
        near(play("Band Split", chained, 42, &[mix.solo(2)]) + 1.0, hat + 1.0, "the high band soloed");
        let left = play("Band Split", chained, 42, &[mix.mute(2)]);
        assert!(left < hat * 0.3, "the high band muted, chained {chained}: {left} against {hat}");
        // Panned all the way to one side (its highest) it is on that side alone, 3 dB up there.
        assert!(play("Band Split", chained, 42, &[mix.pan(2)]) != hat);
    }
}

/// How loud what is above 1 kHz in `out` is at most, which a tick is and a bass isn't.
fn tick(out: &[f32]) -> f32 {
    // Four one-pole highpasses in a row.
    let keep = (-std::f64::consts::TAU * 1000.0 / SR as f64).exp();
    let mut held = [[0.0f64; 2]; 4];
    let left = out.iter().map(|x| {
        held.iter_mut().fold(*x as f64, |x, [was, y]| {
            *y = keep * (*y + x - *was);
            *was = x;
            *y
        })
    });
    left.skip(SR as usize / 10).fold(0.0f64, |most, y| most.max(y.abs())) as f32
}

/// A tone of 55 Hz through `name`, with chains on its outputs or none, `late` devices in the first's.
fn bass_through(name: &str, chained: bool, late_by: u32) -> (Project, Rig) {
    let (mut project, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    let tone: Vec<f32> = (0..(SR * 6.0) as usize).map(|i| (std::f32::consts::TAU * 55.0 * i as f32 / SR).sin() * 0.2).collect();
    rig.media.as_mut().unwrap().insert_audio(std::path::Path::new("/virtual/bass.wav"), crate::audio_data::AudioBuffer::new(SR as u32, tone.clone(), tone));
    let track = project.tracks[0].id;
    let clip = &mut project.tracks[0].clips[0];
    (clip.start, clip.length) = (0.0, 12.0);
    if let crate::model::ClipContent::Audio(m) = &mut clip.content {
        m.path = Some("/virtual/bass.wav".into());
    }
    let id = project.new_id();
    project.tracks[0].devices.push(Device::create(name, id).unwrap());
    let first = |project: &mut Project| project.tracks[0].devices.last_mut().unwrap().branch = Some(crate::model::Branch { source: id, output: 0 });
    if chained {
        let eq = project.new_id();
        project.tracks[0].devices.push(Device::create("EQ", eq).unwrap());
        first(&mut project);
    }
    if late_by > 0 {
        late(&mut project, track, late_by);
        first(&mut project);
    }
    rig.sync(&project, false);
    (project, rig)
}

#[test]
fn an_output_muted_or_soloed_while_it_plays_doesnt_tick() {
    for name in ["Audio Layer", "Band Split"] {
        for chained in [false, true] {
            let (mut project, mut rig) = bass_through(name, chained, 0);
            let mix = project.tracks[0].devices[0].output_mix().unwrap();
            let still = capture(&mut rig, 0.5);
            // Each at another place in the wave.
            let mut out = still.clone();
            for param in [mix.mute(0), mix.solo(1)] {
                for on in [1.0, 0.0] {
                    project.tracks[0].devices[0].params[param].value = on;
                    rig.sync(&project, false);
                    let part = capture(&mut rig, 0.2);
                    let (now, all) = (rms(&part[part.len() / 2..]), rms(&still[still.len() / 2..]));
                    assert!(if on > 0.5 { now < all * 0.55 } else { (now / all - 1.0).abs() < 0.05 }, "{name}, chained {chained}, {param} at {on}: {now} of {all}");
                    out.extend(part);
                }
            }
            let (left, most) = (20.0 * tick(&out).log10(), 20.0 * tick(&still).log10());
            assert!(left < -65.0, "{name}, chained {chained}: {left:.1} dB of a tick, {most:.1} without");
        }
    }
}

#[test]
fn muting_an_output_leaves_everything_as_late_as_it_was() {
    let (mut project, mut rig) = bass_through("Audio Layer", true, 10);
    let mix = crate::model::layer::MIX;
    let late = |project: &Project| snapshot::build(project, false, None, SR, &mut Default::default(), None, None, &mut HashSet::new()).latency;
    let before = late(&project);
    assert!(before > 0);
    capture(&mut rig, 0.5);
    let (mut other, mut muted) = bass_through("Audio Layer", true, 10);
    capture(&mut muted, 0.5);
    other.tracks[0].devices[0].params[mix.mute(0)].value = 1.0;
    muted.sync(&other, false);
    assert_eq!(late(&other), before);
    // Silence in place of the one that is late, the other as it was with it: half of both, sample by sample.
    let (both, left) = (capture(&mut rig, 0.5), capture(&mut muted, 0.5));
    let off = both.iter().zip(&left).skip(4800).map(|(a, b)| (a / 2.0 - b).abs()).fold(0.0, f32::max);
    assert!(off < 2e-3, "{off}");
    project.tracks[0].devices[0].params[mix.solo(1)].value = 1.0;
    assert_eq!(late(&project), before);
}

#[test]
fn a_layer_muted_as_a_note_is_held_has_none_hanging_when_it_is_back() {
    let mix = crate::model::layer::MIX;
    let (mut project, keys) = instrument_layers([(0.0, 0.0), (-60.0, 0.0)], &[0]);
    let mut live = LiveRig::new(&project, Some(keys), false);
    live.note(60, 1.0);
    assert!(live.rig.run(0.3).0 > 0.01);
    let set = |project: &mut Project, live: &mut LiveRig, on: f32| {
        project.tracks[0].devices.iter_mut().find(|d| d.is_layer()).unwrap().params[mix.mute(0)].value = on;
        live.rig.sync(project, false);
    };
    set(&mut project, &mut live, 1.0);
    live.rig.run(0.1);
    assert!(live.rig.run(0.2).0 < 1e-6, "muted");
    set(&mut project, &mut live, 0.0);
    live.rig.run(0.1);
    assert!(live.rig.run(0.2).0 > 0.01, "the note is still held");
    set(&mut project, &mut live, 1.0);
    live.note(60, 0.0);
    live.rig.run(2.0);
    set(&mut project, &mut live, 0.0);
    live.rig.run(0.1);
    assert!(live.rig.run(0.3).0 < 1e-3, "let go of while it was muted");
}

#[test]
fn video_clip_audio_plays() {
    let (_, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Video);
    let out = capture(&mut rig, 3.0);
    assert!(rms(&out[(1.2 * SR) as usize..(2.8 * SR) as usize]) > 0.3);
}

struct LiveRig {
    rig: Rig,
    live: rtrb::Producer<super::LiveEvent>,
    played: rtrb::Consumer<super::Played>,
}

fn synth_project() -> (Project, Uid, Uid) {
    let mut project = Project::empty();
    project.tempo = 120.0;
    let keys = project.add_track("Keys");
    let other = project.add_track("Other");
    for track in [keys, other] {
        let id = project.new_id();
        let index = project.track_index(track).unwrap();
        project.tracks[index].devices.push(Device::create("Polysynth", id).unwrap());
    }
    (project, keys, other)
}

impl LiveRig {
    fn new(project: &Project, target: Option<Uid>, looping: bool) -> Self {
        let mut rig = Rig::new();
        let (live, live_rx) = rtrb::RingBuffer::new(256);
        let (played_tx, played) = rtrb::RingBuffer::new(256);
        rig.renderer.connect_live(live_rx, played_tx, target);
        rig.sync(project, looping);
        Self { rig, live, played }
    }

    fn note(&mut self, pitch: u8, velocity: f32) {
        self.live.push(super::LiveEvent::Note { channel: 0, pitch, velocity }).unwrap();
    }

    fn played(&mut self) -> Vec<super::Played> {
        let mut out = Vec::new();
        while let Ok(p) = self.played.pop() {
            out.push(p);
        }
        out
    }
}

#[test]
fn live_notes_sound_while_stopped_and_release_on_note_off() {
    let (project, keys, _) = synth_project();
    let mut live = LiveRig::new(&project, Some(keys), false);
    assert_eq!(live.rig.run(0.1).0, 0.0);
    live.note(60, 0.9);
    let (peak, _) = live.rig.run(0.5);
    assert!(peak > 0.05, "held note peak {peak}");
    let (peak, _) = live.rig.run(0.5);
    assert!(peak > 0.05, "note keeps sounding while held: {peak}");
    live.note(60, 0.0);
    live.rig.run(1.0);
    let (peak, _) = live.rig.run(0.3);
    assert!(peak < 1e-3, "released note decays: {peak}");
    let played = live.played();
    assert_eq!(played.len(), 2);
    assert!(played.iter().all(|p| p.track == keys && !p.playing));
}

#[test]
fn sustain_pedal_holds_notes_until_released() {
    let (project, keys, _) = synth_project();
    let mut live = LiveRig::new(&project, Some(keys), false);
    live.live.push(super::LiveEvent::Control { channel: 0, controller: 64, value: 127 }).unwrap();
    live.note(64, 0.9);
    live.rig.run(0.2);
    live.note(64, 0.0);
    live.rig.run(1.0);
    assert!(live.rig.run(0.2).0 > 0.05, "pedal keeps the note");
    live.live.push(super::LiveEvent::Control { channel: 0, controller: 64, value: 0 }).unwrap();
    live.rig.run(1.0);
    assert!(live.rig.run(0.2).0 < 1e-3);
    let offs = live.played().iter().filter(|p| p.velocity == 0.0).count();
    assert_eq!(offs, 1);
}

#[test]
fn changing_target_releases_notes_on_the_old_track() {
    let (project, keys, other) = synth_project();
    let mut live = LiveRig::new(&project, Some(keys), false);
    live.note(60, 0.9);
    live.rig.run(0.2);
    live.rig.commands.push(Command::LiveTarget(Some(other))).ok();
    live.rig.run(1.0);
    assert!(live.rig.run(0.2).0 < 1e-3, "old track went quiet");
    live.note(67, 0.9);
    assert!(live.rig.run(0.2).0 > 0.05, "new target plays");
    assert_eq!(live.played().last().map(|p| p.track), Some(other));
}

#[test]
fn played_notes_carry_playhead_and_loop_lap() {
    let (mut project, keys, _) = synth_project();
    project.loop_range = (0.0, 2.0);
    let mut live = LiveRig::new(&project, Some(keys), true);
    live.rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    live.rig.run(0.5);
    live.note(60, 0.8);
    live.rig.run(1.0);
    live.note(60, 0.0);
    live.rig.run(0.1);
    let played = live.played();
    assert_eq!(played.len(), 2);
    assert!(played[0].playing && played[0].lap == 0);
    assert!((played[0].beat - 1.0).abs() < 0.03, "on at {}", played[0].beat);
    assert_eq!(played[1].lap, 1);
    assert!((played[1].beat - 1.0).abs() < 0.05, "off at {}", played[1].beat);
    assert_eq!(live.rig.shared.lap.load(Ordering::Relaxed), 1);
    // Played again, the count goes on from there: read while stopped, it is what the next lap
    // counts from, never one left over from before.
    live.rig.commands.push(Command::Pause).ok();
    live.rig.run(0.1);
    live.rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    live.rig.run(0.1);
    live.note(62, 0.8);
    live.rig.run(0.1);
    assert_eq!(live.played().last().map(|p| (p.pitch, p.lap)), Some((62, 1)));
    assert_eq!(live.rig.shared.lap.load(Ordering::Relaxed), 1);
}

#[test]
fn held_live_notes_survive_loop_wraps() {
    let (mut project, keys, _) = synth_project();
    project.loop_range = (0.0, 1.0);
    let mut live = LiveRig::new(&project, Some(keys), true);
    live.rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    live.note(60, 0.9);
    live.rig.run(2.0);
    assert!(live.rig.run(0.3).0 > 0.05);
}

#[test]
fn count_in_clicks_before_the_playhead_moves() {
    let mut project = Project::empty();
    project.tempo = 120.0;
    project.settings.metronome = true;
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 4.0 }).ok();
    let (peak, _) = rig.run(1.0);
    assert!(peak > 0.1, "count-in click {peak}");
    assert_eq!(rig.playhead(), 0.0);
    assert!(rig.shared.counting.load(Ordering::Relaxed));
    rig.run(1.2);
    assert!(!rig.shared.counting.load(Ordering::Relaxed));
    assert!(rig.playhead() > 0.1);
}

#[test]
fn metronome_clicks_on_every_beat() {
    let mut project = Project::empty();
    project.tempo = 120.0;
    project.settings.metronome = true;
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let mut buf = vec![0f32; BLOCK * 2];
    let mut onsets = Vec::new();
    let mut quiet = true;
    for block in 0..(2.0 * SR / BLOCK as f32) as usize {
        rig.renderer.process(&mut buf);
        for (i, x) in buf.iter().step_by(2).enumerate() {
            if quiet && x.abs() > 0.05 {
                onsets.push((block * BLOCK + i) as f32 / SR);
                quiet = false;
            } else if !quiet && x.abs() < 1e-4 {
                quiet = true;
            }
        }
    }
    let starts: Vec<f32> = onsets.iter().copied().fold(Vec::new(), |mut v, t| {
        if v.last().is_none_or(|l: &f32| t - l > 0.2) {
            v.push(t);
        }
        v
    });
    assert_eq!(starts.len(), 4, "{starts:?}");
    for (k, t) in starts.iter().enumerate() {
        assert!((t - k as f32 * 0.5).abs() < 0.003, "click {k} at {t}");
    }
}

#[test]
fn looped_midi_clips_repeat_their_notes() {
    let mut project = Project::empty();
    let t = project.add_track("Keys");
    let mut clip = project.new_clip(crate::model::ClipKind::Midi, 4.0, 6.0);
    if let crate::model::ClipContent::Midi(m) = &mut clip.content {
        m.add(crate::model::Note::new(60, 0.5, 1.0, 0.8));
        m.add(crate::model::Note::new(62, 2.5, 1.0, 0.8));
    }
    clip.loop_region = Some((0.0, 2.0));
    project.track_mut(t).unwrap().clips.push(clip);
    let mut known = Default::default();
    let snapshot = snapshot::build(&project, false, None, SR, &mut known, None, None, &mut HashSet::new());
    let starts: Vec<(f64, f64)> = snapshot.tracks[0].notes.iter().map(|(b, n)| (*b, n.end)).collect();
    assert_eq!(starts, vec![(4.5, 5.5), (6.5, 7.5), (8.5, 9.5)]);
}

#[test]
fn looped_audio_clips_repeat_their_region_in_every_mode() {
    use crate::model::{ClipContent, StretchMode, WarpMarker};
    for (mode, looped, expected) in [
        (StretchMode::Off, false, 880.0),
        (StretchMode::Off, true, 440.0),
        (StretchMode::Stretch, true, 440.0),
        (StretchMode::Tonal, true, 440.0),
    ] {
        let mut project = Project::empty();
        project.tempo = 120.0;
        let t = project.add_track("Audio");
        let path = std::path::PathBuf::from("/virtual/two-tone.wav");
        let mut clip = project.new_clip(crate::model::ClipKind::Audio, 2.0, 8.0);
        if let ClipContent::Audio(m) = &mut clip.content {
            m.path = Some(path.clone());
            m.stretch = mode;
            if mode != StretchMode::Off {
                m.markers = vec![WarpMarker { id: 1, beat: 0.0, source: 0.0 }, WarpMarker { id: 2, beat: 8.0, source: 4.0 }];
            }
        }
        if looped {
            clip.loop_region = Some((0.0, 1.0));
        }
        project.track_mut(t).unwrap().clips.push(clip);
        let mut rig = Rig::new();
        let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
        let n = (SR * 6.0) as usize;
        let tone: Vec<f32> = (0..n)
            .map(|i| {
                let f = if i < (SR * 0.5) as usize { 440.0 } else { 880.0 };
                (std::f32::consts::TAU * f * i as f32 / SR).sin() * 0.5
            })
            .collect();
        media.insert_audio(&path, crate::audio_data::AudioBuffer::new(SR as u32, tone.clone(), tone));
        rig.media = Some(media);
        rig.sync(&project, false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        let out = capture(&mut rig, 5.0);
        let body = &out[(3.55 * SR) as usize..(3.95 * SR) as usize];
        let f = crossings(body);
        assert!((f - expected).abs() < 15.0, "{mode:?} looped={looped}: {f} Hz");
        assert!(rms(body) > 0.2, "{mode:?} looped={looped}: rms {}", rms(body));
    }
}

fn onsets(signal: &[f32]) -> Vec<f64> {
    let mut out = Vec::new();
    let mut quiet = 0usize;
    for (i, x) in signal.iter().enumerate() {
        if x.abs() > 1e-3 {
            if quiet > 2400 || out.is_empty() && quiet == i {
                out.push(i as f64 / SR as f64 * 2.0);
            }
            quiet = 0;
        } else {
            quiet += 1;
        }
    }
    out
}

fn quantize_project(starts: &[f64], fx: &[(&str, &[(usize, f32)])]) -> Project {
    let (mut project, keys, _) = synth_project();
    let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 8.0);
    if let crate::model::ClipContent::Midi(m) = &mut clip.content {
        for s in starts {
            m.add(crate::model::Note::new(60, *s, 0.2, 0.8));
        }
    }
    project.track_mut(keys).unwrap().clips.push(clip);
    for (name, values) in fx {
        let id = project.new_id();
        let mut device = Device::create(name, id).unwrap();
        for (i, v) in *values {
            let p = &mut device.params[*i];
            p.value = p.normalize(*v);
        }
        project.track_mut(keys).unwrap().devices.insert(0, device);
    }
    project
}

#[test]
fn quantize_pulls_early_and_late_clip_notes_onto_the_grid() {
    let starts = [0.9, 2.1, 3.4];
    let mut project = quantize_project(&starts, &[("Quantize", &[(0, 2.0)])]);
    project.loop_range = (0.0, 4.0);
    let mut rig = Rig::new();
    rig.sync(&project, true);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let heard = onsets(&capture(&mut rig, 4.0));
    let expected = [1.0, 2.0, 3.0, 5.0, 6.0, 7.0];
    assert_eq!(heard.len(), expected.len(), "{heard:?}");
    for (h, e) in heard.iter().zip(expected) {
        assert!((h - e).abs() < 0.01, "{heard:?}");
    }
}

#[test]
fn swung_notes_quantize_partially_onto_the_swung_grid() {
    let starts = [0.9, 2.6];
    let mut project = quantize_project(&starts, &[("Quantize", &[(0, 3.0), (1, 50.0)])]);
    project.swing = 1.0;
    project.swing_unit = 0.5;
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let heard = onsets(&capture(&mut rig, 1.6));
    // The notes play swung, and the device pulls them halfway to the 8th nearest as written.
    let groove = crate::model::Groove { origin: 0.0, unit: 0.5, amount: 1.0 };
    let half = |written: f64, grid: f64| groove.heard(written) + (groove.heard(grid) - groove.heard(written)) * 0.5;
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!((heard[0] - half(0.9, 1.0)).abs() < 0.01, "{heard:?}");
    assert!((heard[1] - half(2.6, 2.5)).abs() < 0.01, "{heard:?} against {}", half(2.6, 2.5));
}

#[test]
fn swing_plays_written_notes_late_on_every_second_unit() {
    // Half notes, far enough apart for the synth's tail to die away between them.
    let starts = [0.0, 2.0, 4.0, 6.0];
    let mut project = quantize_project(&starts, &[]);
    project.swing = 1.0;
    project.swing_unit = 2.0;
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let heard = onsets(&capture(&mut rig, 3.9));
    let expected = [0.0, 8.0 / 3.0, 4.0, 4.0 + 8.0 / 3.0];
    assert_eq!(heard.len(), expected.len(), "{heard:?}");
    for (h, e) in heard.iter().zip(expected) {
        assert!((h - e).abs() < 0.01, "a full swing is a triplet feel: {heard:?}");
    }
}

#[test]
fn a_note_echo_rings_on_past_its_clip_and_round_the_loop_and_stops_with_the_song() {
    use crate::model::note_echo as echo;
    let halves: &[(usize, f32)] = &[(echo::DIVISION, 1.0), (echo::REPEATS, 3.0), (echo::VELOCITY, 90.0)];
    let near = |heard: &[f64], expected: &[f64]| assert!(heard.len() == expected.len() && heard.iter().zip(expected).all(|(h, e)| (h - e).abs() < 0.01), "{heard:?}, not {expected:?}");
    // The clip ends at 8; stopped at 11, the last echo doesn't come.
    let mut rig = Rig::new();
    rig.sync(&quantize_project(&[6.0], &[("Note Echo", halves)]), false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    near(&onsets(&capture(&mut rig, 7.0)), &[6.0, 8.0, 10.0, 12.0]);
    let mut rig = Rig::new();
    rig.sync(&quantize_project(&[6.0], &[("Note Echo", halves)]), false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    near(&onsets(&capture(&mut rig, 5.5)), &[6.0, 8.0, 10.0]);
    rig.commands.push(Command::Pause).ok();
    near(&onsets(&capture(&mut rig, 3.0)), &[]);
    // One echo each time round four beats.
    let mut project = quantize_project(&[3.0], &[("Note Echo", &[(echo::DIVISION, 1.0), (echo::REPEATS, 1.0)])]);
    project.loop_range = (0.0, 4.0);
    let mut rig = Rig::new();
    rig.sync(&project, true);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    near(&onsets(&capture(&mut rig, 5.0)), &[3.0, 5.0, 7.0, 9.0]);
}

#[test]
fn a_note_echo_renders_as_it_plays() {
    use crate::model::note_echo as echo;
    let project = quantize_project(&[0.5, 1.3, 2.0], &[("Note Echo", &[(echo::FEEL, 1.0), (echo::UNTIL, 1.0), (echo::TRANSPOSE, 5.0), (echo::RANGE, 2.0), (echo::SPACING, 90.0)])]);
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let live = capture(&mut rig, 5.0);
    let mut offline = super::offline::Offline::new(snapshot::build(&project, false, None, SR, &mut Default::default(), None, None, &mut HashSet::new()), SR, 0.0);
    let mut buf = vec![0f32; live.len() * 2];
    // In pieces of another size than the live ones.
    buf.chunks_mut(2 * 1000).for_each(|b| offline.render(b));
    let render: Vec<f32> = buf.iter().step_by(2).copied().collect();
    // How loud each ten milliseconds are, from the first sound on: a render may be oversampled more.
    let levels = |x: &[f32]| {
        let first = x.iter().position(|x| x.abs() > 1e-3).unwrap();
        x[first..].chunks_exact(480).map(|w| (w.iter().map(|x| x * x).sum::<f32>() / 480.0).sqrt()).collect::<Vec<_>>()
    };
    let (live, render) = (levels(&live), levels(&render));
    let off = live.iter().zip(&render).fold(0f32, |most, (a, b)| most.max((a - b).abs()));
    let loud = live.iter().fold(0f32, |most, x| most.max(*x));
    assert!(loud > 0.05 && off < loud * 0.02, "{off} apart of {loud}");
}

#[test]
fn an_echo_that_gives_way_is_silent_in_every_instrument_that_plays_chords() {
    use crate::model::note_echo as echo;
    // Long notes a clip plays, only the first echo of each heard, a beat after it and one at a time.
    let play = |instrument: &str, notes: &[(u8, f64)], most: f32| {
        let mut project = quantize_project(&[], &[("Note Echo", &[(echo::DIVISION, 2.0), (echo::REPEATS, 1.0), (echo::VELOCITY, 100.0), (echo::THROUGH, 0.0), (echo::MOST, most)])]);
        let id = project.new_id();
        let track = project.tracks.iter_mut().find(|t| t.devices.len() == 2).unwrap();
        track.devices[1] = Device::create(instrument, id).unwrap();
        if let crate::model::ClipContent::Midi(m) = &mut track.clips[0].content {
            for (pitch, start) in notes {
                m.add(crate::model::Note::new(*pitch, *start, 6.0, 0.8));
            }
        }
        let mut rig = Rig::new();
        rig.sync(&project, false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        // From two seconds in, when what gave way has died away.
        let all = capture(&mut rig, 3.0);
        all[(2.0 * SR) as usize..].to_vec()
    };
    // How loud the older one's fundamental is, where the newer has no partial.
    let older = |x: &[f32]| {
        let (turn, len) = (std::f64::consts::TAU * super::dsp::midi_hz(60.0) / SR as f64, x.len() as f64);
        let window = |i: f64| 1.0 - (std::f64::consts::TAU * i / len).cos();
        let sum = |wave: fn(f64) -> f64| x.iter().enumerate().map(|(i, x)| *x as f64 * window(i as f64) * wave(turn * i as f64)).sum::<f64>();
        sum(f64::sin).hypot(sum(f64::cos)) / len
    };
    for instrument in ["Polysynth", "FM Synth", "Wind Synth", "Organ"] {
        let [both, one] = [16.0, 1.0].map(|most| play(instrument, &[(60, 0.0), (67, 0.5)], most));
        assert!(older(&both) > 1e-3 && older(&one) < older(&both) * 0.02, "{instrument}: {} with room, {} without", older(&both), older(&one));
        assert!(rms(&one) > 1e-3, "{instrument}: the newer one sounds");
    }
}

#[test]
fn a_held_keys_echoes_sound_while_stopped_and_end_after_it() {
    use crate::model::note_echo as echo;
    // Only the echoes, a quarter second apart: three of them.
    let mut project = quantize_project(&[], &[("Note Echo", &[(echo::THROUGH, 0.0), (echo::REPEATS, 3.0), (echo::VELOCITY, 100.0)])]);
    let keys = project.tracks.iter().find(|t| t.devices.len() == 2).unwrap().id;
    let mut live = LiveRig::new(&project, Some(keys), false);
    live.rig.run(0.1);
    live.note(60, 0.9);
    assert!(live.rig.run(0.2).0 < 1e-3, "nothing before the first");
    assert!(live.rig.run(0.6).0 > 0.05, "they sound while the key is held");
    live.note(60, 0.0);
    assert!(live.rig.run(0.1).0 > 0.05, "and as much longer than it as they came later");
    live.rig.run(1.5);
    assert!(live.rig.run(0.3).0 < 1e-3, "then they are over");
    // Taken away with a key held and echoes to come, it leaves nothing sounding.
    live.note(60, 0.9);
    live.rig.run(0.6);
    project.track_mut(keys).unwrap().devices.remove(0);
    live.rig.sync(&project, false);
    live.note(60, 0.0);
    live.rig.run(1.0);
    assert!(live.rig.run(0.5).0 < 1e-3, "nor does one taken away");
}

#[test]
fn notes_start_on_their_own_sample_not_their_blocks() {
    // A block is 64 samples; notes between block starts still start where they fall, as late as
    // the Polysynth's coming down from its oversampling (made up for by the latency compensation).
    for start in [1.0, 1.003, 1.0071, 1.01] {
        let mut rig = Rig::new();
        rig.sync(&quantize_project(&[start], &[]), false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        let out = capture(&mut rig, 0.7);
        let first = out.iter().position(|x| x.abs() > 1e-6).unwrap() as f64;
        let due = (start * SR as f64 / 2.0).round() + super::oversample::DELAY as f64;
        assert!((first - due).abs() <= 1.0, "a note at beat {start} starts at sample {first}, due at {due}");
    }
}

#[test]
fn quantize_delays_early_live_notes_to_the_next_grid_line() {
    let (mut project, keys, _) = synth_project();
    let id = project.new_id();
    let mut device = Device::create("Quantize", id).unwrap();
    device.params[0].value = device.params[0].normalize(2.0);
    project.track_mut(keys).unwrap().devices.insert(0, device);
    // A note written on the grid line after, as a measure.
    let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 4.0);
    if let crate::model::ClipContent::Midi(m) = &mut clip.content {
        m.add(crate::model::Note::new(60, 2.0, 0.2, 0.8));
    }
    project.track_mut(keys).unwrap().clips.push(clip);
    let mut live = LiveRig::new(&project, Some(keys), false);
    live.rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let before = capture(&mut live.rig, 0.4);
    assert!(rms(&before) < 1e-6);
    live.note(60, 0.8);
    let mut after = capture(&mut live.rig, 0.25);
    live.note(60, 0.0);
    after.extend(capture(&mut live.rig, 0.75));
    let heard = onsets(&after);
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!((heard[1] - heard[0] - 1.0).abs() < 0.002, "on the grid line, a beat before the written one, to the sample: {heard:?}");
}

#[test]
fn quantize_judges_live_notes_where_they_were_heard_and_waits_past_the_forgiveness() {
    let (mut project, keys, _) = synth_project();
    let id = project.new_id();
    let mut device = Device::create("Quantize", id).unwrap();
    device.params[0].value = device.params[0].normalize(2.0); // a beat
    project.track_mut(keys).unwrap().devices.insert(0, device);
    let mut live = LiveRig::new(&project, Some(keys), false);
    // The driver plays each buffer 100 ms (a fifth of a beat) after it has it, so what is heard
    // trails the beat being rendered by that.
    live.rig.renderer.set_output_delay(4800);
    live.rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let beat = |samples: usize| samples as f64 / SR as f64 * 2.0;
    let mut out = capture(&mut live.rig, 1.125);
    // Rendering about 2.24, heard about 2.04: just after the line at 2, so played at once.
    let first = beat(out.len());
    live.note(60, 0.8);
    out.extend(capture(&mut live.rig, 0.25));
    live.note(60, 0.0);
    out.extend(capture(&mut live.rig, 0.3));
    // Rendering about 3.34, heard about 3.14: later after the line at 3 than the forgiveness (a
    // tenth of a beat), so it waits for the one at 4.
    let second = beat(out.len());
    assert!((second - 0.2 - 3.0) > 0.1, "{second}");
    live.note(62, 0.8);
    out.extend(capture(&mut live.rig, 0.5));
    live.note(62, 0.0);
    out.extend(capture(&mut live.rig, 0.75));
    let heard = onsets(&out);
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!((heard[0] - first).abs() < 0.005, "played at once at {first}: {heard:?}");
    let due = 4.0 + beat(super::oversample::DELAY);
    assert!((heard[1] - due).abs() < 0.002, "waited for the line at 4: {heard:?}");
}

/// What reaches an instrument's place on a track, each with the sample it falls on since the start:
/// the notes, and where it was told to end what a clip plays.
#[derive(Clone, Copy, Debug)]
enum Heard {
    Note(u64, super::dsp::NoteOn),
    Cut(u64),
}

struct Ear {
    heard: Arc<std::sync::Mutex<Vec<Heard>>>,
    now: u64,
}

impl super::dsp::PluginProcessor for Ear {
    fn process(&mut self, ctx: &super::dsp::Context, notes: &[super::dsp::NoteOn], _params: &[f32], _buf: &mut super::dsp::Block, _key: Option<&super::dsp::Block>) {
        let mut heard = self.heard.lock().unwrap();
        for n in notes {
            assert!(n.beat < ctx.beat + ctx.len as f64 * ctx.beats_per_sample + 1e-9, "{n:?} comes ahead of its block, at {}", ctx.beat);
            heard.push(Heard::Note(ctx.frame + ((n.beat - ctx.beat) / ctx.beats_per_sample).round().max(0.0) as u64, *n));
        }
        self.now = ctx.frame + ctx.len as u64;
    }

    fn release_all(&mut self) {
        self.heard.lock().unwrap().push(Heard::Cut(self.now));
    }

    fn stop(&mut self) {}
}

/// The notes `quantize_project`'s track gives its instrument over `seconds` from `start`, its `edit`
/// made, round `round` where there is one, in buffers of `buffer` frames.
fn note_run(starts: &[f64], fx: &[(&str, &[(usize, f32)])], edit: impl Fn(&mut Project), round: Option<(f64, f64)>, start: f64, seconds: f64, buffer: usize) -> Vec<Heard> {
    let mut project = quantize_project(starts, fx);
    edit(&mut project);
    project.loop_range = round.unwrap_or_default();
    let mut rig = Rig::new();
    let mut snapshot = snapshot::build(&project, round.is_some(), None, SR, &mut rig.known, None, None, &mut rig.regions);
    let heard: Arc<std::sync::Mutex<Vec<Heard>>> = Default::default();
    let slot = snapshot.tracks.iter_mut().flat_map(|t| t.devices.iter_mut()).find(|s| matches!(s.processor, Some(super::dsp::Processor::Instrument(_)))).unwrap();
    slot.processor = Some(super::dsp::Processor::Plugin(Box::new(Ear { heard: heard.clone(), now: 0 })));
    assert!(rig.commands.push(Command::Snapshot(snapshot)).is_ok());
    rig.commands.push(Command::Seek { beat: start, seq: 1 }).ok();
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let mut buf = vec![0f32; buffer * 2];
    for _ in 0..(seconds * SR as f64 / buffer as f64) as usize {
        rig.renderer.process(&mut buf);
    }
    let heard = heard.lock().unwrap();
    // From where it starts: the seek and the start end what there was.
    heard.iter().skip_while(|h| matches!(h, Heard::Cut(0))).copied().collect()
}

fn notes_of(heard: &[Heard]) -> Vec<(u64, u8, f32)> {
    heard.iter().filter_map(|h| if let Heard::Note(at, n) = h { Some((*at, n.pitch, n.velocity)) } else { None }).collect()
}

#[test]
fn humanized_notes_come_early_and_late_to_the_sample_whatever_passes_them_on() {
    use crate::model::humanize as h;
    let starts: Vec<f64> = (1..32).map(|k| k as f64 / 4.0).collect();
    let set: &[(usize, f32)] = &[(h::TIMING, 30.0), (h::VELOCITY, 30.0), (h::CHANCE, 80.0)];
    let play = |fx: &[(&str, &[(usize, f32)])], buffer: usize| notes_of(&note_run(&starts, fx, |_| {}, None, 0.0, 4.2, buffer));
    let alone = play(&[("Humanize", set)], 512);
    let due = |at: u64| (at as f64 / 6000.0).round() as u64 * 6000;
    let (early, late) = (alone.iter().filter(|n| n.0 < due(n.0)).count(), alone.iter().filter(|n| n.0 > due(n.0)).count());
    assert!(early >= 6 && late >= 6 && alone.len() < starts.len(), "{early} early, {late} late: {alone:?}");
    assert!(alone.iter().all(|n| n.0.abs_diff(due(n.0)) <= 1441), "within 30 ms");
    // The same in other buffers, and after effects that leave the notes as they are: they pass on
    // what they know as early as it is wanted. (`quantize_project` puts the first of these last.)
    for buffer in [64, 333] {
        assert_eq!(play(&[("Humanize", set)], buffer), alone, "in buffers of {buffer}");
    }
    let quantize: (&str, &[(usize, f32)]) = ("Quantize", &[(0, 4.0)]);
    for before in [vec![("Transpose", &[] as &[(usize, f32)])], vec![quantize], vec![quantize, ("Key Filter", &[]), ("Transpose", &[])]] {
        let chain: Vec<_> = std::iter::once(("Humanize", set)).chain(before.iter().copied()).collect();
        assert_eq!(play(&chain, 512), alone, "after {before:?}");
    }
}

#[test]
fn a_humanized_loop_plays_each_pass_whole_and_alike_or_each_anew() {
    use crate::model::humanize as h;
    let starts: Vec<f64> = (0..24).map(|k| k as f64 / 4.0).collect();
    // A loop that is no whole number of samples, and whose first note is often early.
    let faster = |p: &mut Project| p.tempo = 133.7;
    let samples = SR as f64 * 60.0 / 133.7;
    let passes = |set: &[(usize, f32)], round: Option<(f64, f64)>, start: f64| {
        let heard = note_run(&starts, &[("Humanize", set)], faster, round, start, 8.0, 512);
        // Nothing is cut off right after it started: a loop's first notes play on.
        for w in heard.windows(2) {
            if let [Heard::Note(at, _), Heard::Cut(cut)] = w {
                assert!(cut - at > 1000, "{} samples of {:?}", cut - at, w[0]);
            }
        }
        let mut passes = vec![Vec::new()];
        for h in &heard {
            match h {
                Heard::Cut(_) => passes.push(Vec::new()),
                Heard::Note(at, n) => passes.last_mut().unwrap().push((*at, n.velocity)),
            }
        }
        passes
    };
    for seed in 1..6 {
        let set = |anew: f32| [(h::TIMING, 25.0), (h::VELOCITY, 40.0), (h::SEED, seed as f32), (h::PASSES, anew)];
        // Of each pass, where its notes are from its start and how hard.
        let shape = |passes: &[Vec<(u64, f32)>], k: usize| passes[k].iter().map(|(at, v)| (*at as f64 - k as f64 * 4.0 * samples, *v)).collect::<Vec<_>>();
        let same = |a: &[(f64, f32)], b: &[(f64, f32)]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.0 - b.0).abs() <= 1.5 && a.1 == b.1);
        let alike = passes(&set(0.0), Some((0.0, 4.0)), 0.0);
        assert!(alike.len() >= 4);
        for k in 0..4 {
            assert_eq!(alike[k].len(), 16, "pass {k} of seed {seed}");
            assert!(same(&shape(&alike, k), &shape(&alike, 0)), "pass {k} of seed {seed}: {:?} {:?}", shape(&alike, k), shape(&alike, 0));
        }
        let anew = passes(&set(1.0), Some((0.0, 4.0)), 0.0);
        assert!(same(&shape(&anew, 0), &shape(&alike, 0)), "the first pass is the song's");
        assert!((1..4).all(|k| anew[k].len() == 16 && !same(&shape(&anew, k), &shape(&anew, 0))));
        // A render, which goes round no loop, is as the first pass, but where the loop kept a note in.
        let once = passes(&set(0.0), None, 0.0).concat();
        assert!(once.iter().zip(&alike[0]).filter(|(a, b)| a.0.abs_diff(b.0) <= 1 && a.1 == b.1).count() >= 15);
    }
}

#[test]
fn a_timing_that_moves_gives_no_note_twice_and_none_too_few() {
    use crate::model::{ParamTarget, humanize as h};
    let starts: Vec<f64> = (0..60).map(|k| k as f64 / 8.0).collect();
    // At a tempo where the loop's end falls between two samples, and is where a note starts.
    let tempo = 117.0;
    for (round, most) in [(None, 1.0), (Some((1.0, 4.5)), 1.0), (Some((1.0, 4.5)), 0.0)] {
        let moving = |p: &mut Project| {
            p.tempo = tempo;
            let track = p.tracks.iter_mut().find(|t| t.devices.iter().any(|d| d.name == "Humanize")).unwrap();
            for clip in &mut track.clips {
                if let crate::model::ClipContent::Midi(m) = &mut clip.content {
                    m.notes.iter_mut().for_each(|n| n.length = 0.1);
                }
            }
            let device = track.devices.iter().find(|d| d.name == "Humanize").unwrap().id;
            let lane = track.ensure_lane(ParamTarget::Device { device, param: h::TIMING });
            // Up and down, all the way to none.
            track.automation[lane].points = (0..80).map(|k| crate::model::AutomationPoint::new(k as f64 * 0.21, (k % 2) as f32 * most)).collect();
        };
        let heard = notes_of(&note_run(&starts, &[("Humanize", &[])], moving, round, 0.0, 6.0, 512));
        // None is moved by as much as there is between two.
        let expected = match round {
            None => 60,
            Some(_) => (6.0 * tempo / 60.0 / 0.125).ceil() as usize,
        };
        assert!(heard.len().abs_diff(expected) <= 1, "{round:?} {most}: {} for {expected}", heard.len());
    }
}

#[test]
fn a_note_playback_starts_in_the_middle_of_is_drawn_from_where_it_was_struck() {
    use crate::model::humanize as h;
    let long = |p: &mut Project| {
        for clip in p.tracks.iter_mut().flat_map(|t| t.clips.iter_mut()) {
            if let crate::model::ClipContent::Midi(m) = &mut clip.content {
                m.notes.iter_mut().for_each(|n| n.length = 0.9);
            }
        }
    };
    let starts: Vec<f64> = (0..8).map(|k| k as f64).collect();
    let set: &[(usize, f32)] = &[(h::CHANCE, 50.0), (h::VELOCITY, 50.0)];
    let all = notes_of(&note_run(&starts, &[("Humanize", set)], long, None, 0.0, 4.0, 512));
    assert!((2..7).contains(&all.len()), "{all:?}");
    let beat = |at: u64| (at as f64 / 24000.0).round() as usize;
    for k in 0..8 {
        let heard = notes_of(&note_run(&starts, &[("Humanize", set)], long, None, k as f64 + 0.5, 0.1, 512));
        let was: Vec<f32> = all.iter().filter(|n| beat(n.0) == k).map(|n| n.2).collect();
        assert_eq!(heard.iter().map(|n| n.2).collect::<Vec<_>>(), was, "from the middle of note {k}");
        assert!(heard.iter().all(|n| n.0 == 0), "at once");
    }
}

/// Makes each of a clip's notes a chord: a third and a fifth go with it.
fn triads(project: &mut Project) {
    for clip in project.tracks.iter_mut().flat_map(|t| t.clips.iter_mut()) {
        if let crate::model::ClipContent::Midi(m) = &mut clip.content {
            let starts: Vec<f64> = m.notes.iter().map(|n| n.start).collect();
            for (start, pitch) in starts.iter().flat_map(|s| [(*s, 64), (*s, 67)]) {
                m.add(crate::model::Note::new(pitch, start, 0.2, 0.8));
            }
        }
    }
}

#[test]
fn a_strum_ends_on_the_beat_to_the_sample_whatever_passes_its_notes_on_and_goes_by_the_bar() {
    use crate::model::strum as s;
    // Up on the beats and down between, over a 32nd: 3000 samples.
    let starts: Vec<f64> = (2..14).map(|k| k as f64 / 2.0).collect();
    let set: &[(usize, f32)] = &[(s::SYNC, 1.0), (s::BEAT, 1.0), (s::VELOCITY, 0.0)];
    let play = |fx: &[(&str, &[(usize, f32)])], start: f64, buffer: usize| notes_of(&note_run(&starts, fx, triads, None, start, 3.0, buffer));
    let alone = play(&[("Strum", set)], 0.0, 512);
    let mut due: Vec<(u64, u8)> = Vec::new();
    for (k, start) in starts.iter().enumerate().take_while(|(_, s)| **s < 6.0) {
        let up = if k % 2 == 0 { [60, 64, 67] } else { [67, 64, 60] };
        due.extend(up.iter().zip([3000, 1500, 0]).map(|(p, before)| ((start * 24000.0) as u64 - before, *p)));
    }
    let near = |heard: &[(u64, u8, f32)], due: &[(u64, u8)]| heard.iter().zip(due).all(|(h, d)| h.0.abs_diff(d.0) <= 1 && h.1 == d.1);
    assert!(alone.len() >= due.len() && near(&alone, &due), "{alone:?}");
    for buffer in [64, 333] {
        assert!(near(&play(&[("Strum", set)], 0.0, buffer), &due), "in buffers of {buffer}");
    }
    // (`quantize_project` puts the first of these last.)
    let quantize: (&str, &[(usize, f32)]) = ("Quantize", &[(0, 4.0)]);
    for before in [vec![("Transpose", &[] as &[(usize, f32)])], vec![quantize], vec![quantize, ("Key Filter", &[]), ("Transpose", &[])]] {
        let chain: Vec<_> = std::iter::once(("Strum", set)).chain(before.iter().copied()).collect();
        assert!(near(&play(&chain, 0.0, 512), &due), "after {before:?}");
    }
    // From the middle it goes on as it was; the chord it starts right on is only as much later.
    let from = play(&[("Strum", set)], 1.5, 512);
    assert_eq!(from[..3].iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), [(0, 67), (1500, 64), (3000, 60)]);
    let rest: Vec<(u64, u8)> = due[6..].iter().map(|(at, p)| (at - 36000, *p)).collect();
    assert!(near(&from[3..], &rest), "{from:?}");
}

#[test]
fn a_strummed_loop_plays_each_pass_whole() {
    use crate::model::strum as s;
    // Ending on the beat, and starting there with a last chord still being struck as the loop goes round.
    for (beat, last) in [(1.0, None), (0.0, Some(3.95))] {
        let starts: Vec<f64> = (0..8).map(|k| k as f64 / 2.0).chain(last).collect();
        let heard = note_run(&starts, &[("Strum", &[(s::SYNC, 1.0), (s::BEAT, beat)])], triads, Some((0.0, 4.0)), 0.0, 8.0, 512);
        for w in heard.windows(2) {
            if let [Heard::Note(at, n), Heard::Cut(cut)] = w {
                assert!(cut - at > 1000, "{n:?} is cut off right after it started");
            }
        }
        let passes: Vec<Vec<(u64, u8)>> = (0..4).map(|k| notes_of(&heard).iter().filter(|n| n.0 / 96000 == k).map(|n| (n.0 % 96000, n.1)).collect()).collect();
        assert!(passes.iter().all(|p| p[0] == (0, 60)), "the first starts with the loop: {passes:?}");
        assert!(passes[1..].iter().all(|p| p.len() == starts.len() * 3 && *p == passes[1]), "{passes:?}");
    }
}

#[test]
fn a_strum_whose_time_moves_gives_no_note_twice_and_none_too_few() {
    use crate::model::{ParamTarget, strum as s};
    let starts: Vec<f64> = (0..15).map(|k| k as f64 / 2.0).collect();
    for round in [None, Some((1.0, 4.5))] {
        let moving = |p: &mut Project| {
            triads(p);
            let track = p.tracks.iter_mut().find(|t| t.devices.iter().any(|d| d.name == "Strum")).unwrap();
            let device = track.devices.iter().find(|d| d.name == "Strum").unwrap().id;
            let lane = track.ensure_lane(ParamTarget::Device { device, param: s::TIME });
            // Between none and an eighth.
            track.automation[lane].points = (0..80).map(|k| crate::model::AutomationPoint::new(k as f64 * 0.21, (k % 2) as f32 * 0.7)).collect();
        };
        let heard = notes_of(&note_run(&starts, &[("Strum", &[(s::BEAT, 1.0)])], moving, round, 0.0, 3.0, 512));
        // Six beats: a chord every half of one, the last of them maybe begun.
        assert!((36..=39).contains(&heard.len()), "{round:?}: {}: {heard:?}", heard.len());
    }
}

#[test]
fn what_is_heard_ahead_of_a_change_of_scale_gets_the_scale_where_it_plays() {
    use crate::model::{Scale, ScaleKind, strum as s};
    // C minor, then C major from the second bar: the third of the chord there is E, and E flat before.
    let scales = |p: &mut Project| {
        p.scale = Some(Scale { root: 0, kind: ScaleKind::Minor });
        let meter = p.meter_at(0.0);
        p.sections.push(crate::model::Section { start: 4.0, scale: Some(Scale { root: 0, kind: ScaleKind::Major }), ..meter });
    };
    let set: &[(usize, f32)] = &[(s::BEAT, 1.0), (s::TIME, 200.0), (s::DIRECTION, 0.0)];
    let played = |fx: &str, edit: &dyn Fn(&mut Project)| notes_of(&note_run(&[3.0, 4.0], &[("Strum", set), (fx, &[])], edit, None, 0.0, 2.5, 512));
    for heard in [
        played("Key Filter", &|p| {
            triads(p);
            scales(p);
        }),
        played("Chord", &scales),
    ] {
        assert_eq!(heard.iter().map(|n| n.1).collect::<Vec<_>>(), [60, 63, 67, 60, 64, 67], "{heard:?}");
        assert!(heard[2].0 == 72000 && heard[5].0 == 96000, "on the beat: {heard:?}");
    }
}

#[test]
fn key_filter_snaps_notes_to_the_project_scale() {
    use super::note_fx::KeyFilter;
    use super::dsp::{Context, NoteBuffer, NoteEffect, NoteOn};
    let scale = crate::model::Scale { root: 0, kind: crate::model::ScaleKind::Major };
    let ctx = Context { sample_rate: SR, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: 0, scale: scale.mask(), swing: Default::default(), oversample: 4, behind: 0.0 };
    let run = |mode: f32, input: &[NoteOn], fx: &mut KeyFilter| {
        let mut buf = NoteBuffer::default();
        for n in input {
            buf.push(*n);
        }
        let mut out = NoteBuffer::default();
        fx.process(&ctx, &[mode], &buf, &mut out);
        out.as_slice().iter().map(|n| (n.pitch, n.is_off())).collect::<Vec<_>>()
    };
    let timed = |pitch| NoteOn { pitch, velocity: 0.8, beat: 0.0, end: 1.0, channel: 0 };
    let mut fx = KeyFilter::default();
    assert_eq!(run(0.0, &[timed(60), timed(61), timed(66)], &mut fx), vec![(60, false), (65, false)], "two on one note at once are one");
    assert_eq!(run(1.0, &[timed(61), timed(70)], &mut fx), vec![(62, false), (71, false)]);
    assert_eq!(run(2.0, &[timed(61)], &mut fx), vec![(60, false)]);
    assert_eq!(run(3.0, &[timed(61), timed(64)], &mut fx), vec![(64, false)]);
    assert_eq!(run(0.0, &[NoteOn::held(60, 0.8), NoteOn::held(61, 0.8)], &mut fx), vec![(60, false)]);
    assert_eq!(run(0.0, &[NoteOn::off(61)], &mut fx), vec![]);
    assert_eq!(run(0.0, &[NoteOn::off(60)], &mut fx), vec![(60, true)]);
}

#[test]
fn notes_at_the_loop_start_trigger_on_every_pass() {
    let mut project = quantize_project(&[0.0], &[]);
    project.loop_range = (0.0, 2.0);
    let mut rig = Rig::new();
    rig.sync(&project, true);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let heard = onsets(&capture(&mut rig, 3.0));
    assert_eq!(heard.len(), 3, "{heard:?}");
    for (h, e) in heard.iter().zip([0.0, 2.0, 4.0]) {
        assert!((h - e).abs() < 0.01, "{heard:?}");
    }
}

#[test]
fn playback_starting_inside_a_note_plays_it() {
    let (mut project, keys, _) = synth_project();
    let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 8.0);
    if let crate::model::ClipContent::Midi(m) = &mut clip.content {
        m.add(crate::model::Note::new(60, 0.0, 6.0, 0.8));
    }
    project.track_mut(keys).unwrap().clips.push(clip);
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Seek { beat: 2.0, seq: 1 }).ok();
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let audio = capture(&mut rig, 0.5);
    assert!(rms(&audio[..4800]) > 0.01, "chased note is silent");
}

#[test]
fn recording_clip_keeps_old_notes_and_mutes_new_ones() {
    let mut project = Project::empty();
    let t = project.add_track("Keys");
    let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 4.0);
    if let crate::model::ClipContent::Midi(m) = &mut clip.content {
        m.add(crate::model::Note::new(60, 0.0, 1.0, 0.8));
        m.add(crate::model::Note::new(64, 2.0, 1.0, 0.8));
    }
    let id = clip.id;
    let kept = match &clip.content {
        crate::model::ClipContent::Midi(m) => m.notes.iter().filter(|n| n.pitch == 60).map(|n| n.id).collect(),
        _ => unreachable!(),
    };
    project.track_mut(t).unwrap().clips.push(clip);
    let silent = Some((id, Arc::new(kept)));
    let snapshot = snapshot::build(&project, false, silent, SR, &mut Default::default(), None, None, &mut HashSet::new());
    let pitches: Vec<u8> = snapshot.tracks[0].notes.iter().map(|(_, n)| n.pitch).collect();
    assert_eq!(pitches, vec![60]);
}

#[test]
fn missing_plugins_are_reported_not_fatal() {
    let mut project = Project::empty();
    let t = project.add_track("Synth");
    let id = project.new_id();
    let mut device = Device::create("Polysynth", id).unwrap();
    device.name = "Ghost".into();
    device.kind = crate::model::DeviceKind::Instrument;
    device.plugin = Some(crate::model::PluginRef {
        format: crate::model::PluginFormat::Clap,
        id: "com.example.ghost".into(),
        path: "/nowhere/ghost.clap".into(),
        state: Some(Arc::from(&b"saved"[..])),
    });
    project.track_mut(t).unwrap().devices.push(device);
    let mut plugins = crate::plugin::Plugins::new(Arc::new(|| {}));
    let snapshot = snapshot::build(&project, false, None, SR, &mut Default::default(), Some(&mut plugins), None, &mut HashSet::new());
    let slots = &snapshot.tracks[0].devices;
    assert!(slots.len() == 1 && !slots[0].enabled && slots[0].processor.is_none(), "only its place is there");
    let error = plugins.error(id).cloned().unwrap_or_default();
    assert!(error.contains("not installed"), "{error}");
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    rig.run(0.2);
    assert_eq!(project.track(t).unwrap().devices[0].plugin.as_ref().unwrap().state.as_deref(), Some(&b"saved"[..]));
}

#[test]
fn groups_mix_their_tracks_like_busses() {
    let level = |project: &Project| {
        let mut rig = Rig::new();
        rig.sync(project, false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        rms(&capture(&mut rig, 0.5)[4800..])
    };
    let mut project = quantize_project(&[0.0], &[]);
    if let Some(c) = project.tracks[0].clips.first_mut() {
        c.length = 8.0;
        if let crate::model::ClipContent::Midi(m) = &mut c.content {
            m.notes[0].length = 4.0;
        }
    }
    let keys = project.tracks[0].id;
    let inner = project.group_tracks(&[keys]).unwrap();
    let outer = project.group_tracks(&[inner]).unwrap();
    let base = level(&project);
    assert!(base > 0.01, "nested groups lost the signal");
    project.track_mut(outer).unwrap().mute = true;
    assert!(level(&project) < 1e-5);
    project.track_mut(outer).unwrap().mute = false;
    let down = project.track_mut(inner).unwrap();
    down.volume.value = down.volume.normalize(-60.0);
    assert!(level(&project) < 1e-5);
    let down = project.track_mut(inner).unwrap();
    down.volume.value = down.volume.normalize(-6.0);
    let quieter = level(&project);
    assert!((quieter / base - 0.5).abs() < 0.05, "{quieter} vs {base}");
}

#[test]
fn a_looped_clips_fades_are_heard_in_every_pass() {
    use crate::model::ClipContent;
    let mut project = Project::empty();
    project.tempo = 120.0;
    let t = project.add_track("Audio");
    let path = std::path::PathBuf::from("/virtual/tone.wav");
    let mut clip = project.new_clip(crate::model::ClipKind::Audio, 0.0, 8.0);
    if let ClipContent::Audio(m) = &mut clip.content {
        m.path = Some(path.clone());
    }
    (clip.loop_region, clip.loop_fades) = (Some((0.0, 2.0)), (0.0, 1.0));
    project.track_mut(t).unwrap().clips.push(clip);
    let mut rig = Rig::new();
    let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
    let tone: Vec<f32> = (0..(SR * 4.0) as usize).map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / SR).sin() * 0.5).collect();
    media.insert_audio(&path, crate::audio_data::AudioBuffer::new(SR as u32, tone.clone(), tone));
    rig.media = Some(media);
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let out = capture(&mut rig, 4.0);
    let level = |from: f32| rms(&out[(from * SR) as usize..((from + 0.04) * SR) as usize]);
    // A pass a second, the second half of each going down.
    for pass in 0..4 {
        let (full, late) = (level(pass as f32 + 0.3), level(pass as f32 + 0.94));
        assert!(full > 0.2 && late < full * 0.25, "pass {pass}: {full}, then {late}");
    }
}

#[test]
fn reversed_slices_play_backwards_and_fades_shape_the_clip() {
    use crate::model::{ClipContent, StretchMode, WarpMarker};
    for mode in [StretchMode::Off, StretchMode::Stretch] {
        let mut project = Project::empty();
        project.tempo = 120.0;
        let t = project.add_track("Audio");
        let path = std::path::PathBuf::from("/virtual/two-tone.wav");
        let mut clip = project.new_clip(crate::model::ClipKind::Audio, 2.0, 8.0);
        clip.fade_in = 2.0;
        if let ClipContent::Audio(m) = &mut clip.content {
            m.path = Some(path.clone());
            m.stretch = mode;
            if mode != StretchMode::Off {
                m.markers = vec![WarpMarker { id: 1, beat: 0.0, source: 0.0 }, WarpMarker { id: 2, beat: 8.0, source: 4.0 }];
            }
        }
        assert!(clip.reverse_range(2.0, 10.0, crate::model::View::Song));
        project.track_mut(t).unwrap().clips.push(clip);
        let mut rig = Rig::new();
        let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
        let n = (SR * 6.0) as usize;
        let tone: Vec<f32> = (0..n)
            .map(|i| {
                let f = if i < (SR * 0.5) as usize { 440.0 } else { 880.0 };
                (std::f32::consts::TAU * f * i as f32 / SR).sin() * 0.5
            })
            .collect();
        media.insert_audio(&path, crate::audio_data::AudioBuffer::new(SR as u32, tone.clone(), tone));
        rig.media = Some(media);
        rig.sync(&project, false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        let out = capture(&mut rig, 5.0);
        let tail = &out[(4.6 * SR) as usize..(4.95 * SR) as usize];
        let f = crossings(tail);
        assert!((f - 440.0).abs() < 15.0, "{mode:?}: reversed tail {f} Hz");
        let head = rms(&out[(1.02 * SR) as usize..(1.1 * SR) as usize]);
        let body = rms(&out[(2.5 * SR) as usize..(2.9 * SR) as usize]);
        assert!(head < body * 0.4 && body > 0.2, "{mode:?}: head {head} body {body}");
    }
}

#[test]
fn a_slice_longer_than_what_it_has_to_play_ends_in_silence() {
    use crate::model::{ClipContent, StretchMode, WarpMarker};
    for mode in [StretchMode::Off, StretchMode::Repitch, StretchMode::Beats, StretchMode::Stretch, StretchMode::Tonal] {
        for reversed in [false, true] {
            let mut project = Project::empty();
            project.tempo = 120.0;
            let t = project.add_track("Audio");
            let path = std::path::PathBuf::from("/virtual/short.wav");
            let mut clip = project.new_clip(crate::model::ClipKind::Audio, 0.0, 8.0);
            if let ClipContent::Audio(m) = &mut clip.content {
                m.path = Some(path.clone());
                m.stretch = mode;
                if mode != StretchMode::Off {
                    m.markers = vec![WarpMarker { id: 1, beat: 0.0, source: 0.0 }, WarpMarker { id: 2, beat: 2.0, source: 1.0 }];
                }
                // The file's second, played either way, by a slice made two beats longer than it.
                m.slices.begin((0.0, 2.0));
                let id = m.slices[0].id;
                if reversed {
                    m.slices.flip(id);
                }
                assert_eq!(m.slices.trim_end(id, 4.0), Some(4.0));
            }
            project.track_mut(t).unwrap().clips.push(clip);
            let mut rig = Rig::new();
            let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
            // Loud at its first sample and its last, so holding either would be heard.
            let tone: Vec<f32> = (0..SR as usize).map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / SR).cos() * 0.5).collect();
            media.insert_audio(&path, crate::audio_data::AudioBuffer::new(SR as u32, tone.clone(), tone));
            rig.media = Some(media);
            rig.sync(&project, false);
            rig.commands.push(Command::Play { count_in: 0.0 }).ok();
            let out = capture(&mut rig, 2.0);
            let (heard, after) = (rms(&out[(0.3 * SR) as usize..(0.7 * SR) as usize]), rms(&out[(1.2 * SR) as usize..(1.9 * SR) as usize]));
            assert!(heard > 0.2 && after < 1e-3, "{mode:?}, reversed {reversed}: {heard} then {after}");
        }
    }
}

#[test]
fn fades_around_a_cut_dip_the_audio_there() {
    use crate::model::ClipContent;
    let mut project = Project::empty();
    project.tempo = 120.0;
    let t = project.add_track("Audio");
    let path = std::path::PathBuf::from("/virtual/tone.wav");
    let mut clip = project.new_clip(crate::model::ClipKind::Audio, 0.0, 8.0);
    if let ClipContent::Audio(m) = &mut clip.content {
        m.path = Some(path.clone());
        let after = m.slices.cut(4.0, (0.0, 8.0)).unwrap();
        let before = m.slices.at(1.0).unwrap().id;
        m.slices.set_fades(before, None, Some(1.0));
        m.slices.set_fades(after, Some(1.0), None);
    }
    project.track_mut(t).unwrap().clips.push(clip);
    let mut rig = Rig::new();
    let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
    let tone: Vec<f32> = (0..(SR * 6.0) as usize).map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / SR).sin() * 0.5).collect();
    media.insert_audio(&path, crate::audio_data::AudioBuffer::new(SR as u32, tone.clone(), tone));
    rig.media = Some(media);
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let out = capture(&mut rig, 3.0);
    let at_cut = rms(&out[(1.97 * SR) as usize..(2.03 * SR) as usize]);
    let before = rms(&out[(1.0 * SR) as usize..(1.4 * SR) as usize]);
    let after = rms(&out[(2.6 * SR) as usize..(2.9 * SR) as usize]);
    assert!(at_cut < before * 0.15 && before > 0.2 && after > 0.2, "cut {at_cut} before {before} after {after}");
}

/// How loud a clip of a file that is as loud all along is heard at each hundredth of a second, and how
/// loud it is drawn there.
fn heard_and_drawn(edit: impl FnOnce(&mut crate::model::Clip), seconds: f32) -> Vec<(f32, f32)> {
    use crate::model::ClipContent;
    let mut project = Project::empty();
    project.tempo = 60.0;
    let t = project.add_track("Audio");
    let path = std::path::PathBuf::from("/virtual/level.wav");
    let mut clip = project.new_clip(crate::model::ClipKind::Audio, 0.0, seconds as f64);
    if let ClipContent::Audio(m) = &mut clip.content {
        m.path = Some(path.clone());
    }
    edit(&mut clip);
    project.track_mut(t).unwrap().clips.push(clip.clone());
    let mut rig = Rig::new();
    let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
    let level = vec![0.2; (SR * 8.0) as usize];
    media.insert_audio(&path, crate::audio_data::AudioBuffer::new(SR as u32, level.clone(), level));
    rig.media = Some(media);
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let out = capture(&mut rig, seconds);
    (2..(seconds * 100.0) as usize - 2)
        .map(|k| {
            let at = k as f64 / 100.0;
            let drawn = clip.sounding_at(at, 1.0).iter().map(|s| s.2).sum();
            (out[(at * SR as f64) as usize].abs() / 0.2, drawn)
        })
        .collect()
}

#[test]
fn a_clip_and_the_slice_at_its_edge_fade_once_and_as_drawn() {
    // As joining and trimming left one: the clip fades in, and so does the slice that starts with it;
    // and at its end one whose own end lies past the clip's.
    let faded = |clip: &mut crate::model::Clip| {
        let slices = clip.content.slices_mut();
        let after = slices.cut(2.0, (0.0, 4.0)).unwrap();
        let first = slices.at(1.0).unwrap().id;
        slices.set_fades(first, Some(0.5), Some(0.5));
        slices.set_fades(after, None, Some(1.0));
        clip.fade_in = 1.0;
        clip.length = 3.5;
        assert_eq!(clip.fades(), (1.0, 0.0));
    };
    let levels = heard_and_drawn(faded, 3.5);
    // But for the moment where a slice starts, which is eased into.
    for (k, (heard, drawn)) in levels.iter().enumerate().filter(|(k, _)| *k != 198) {
        assert!((heard - drawn).abs() < 0.03, "at {}: {heard} heard, {drawn} drawn", (k + 2) as f64 / 100.0);
    }
    let half = levels[48].0;
    assert!((half - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.02, "one fade, not two: {half}");
}

#[test]
fn a_looped_clip_fades_at_its_ends_over_the_fades_of_its_passes_as_drawn() {
    let set = |clip: &mut crate::model::Clip| {
        clip.set_loop(Some((0.0, 1.0)));
        clip.set_fades(Some(0.25), Some(0.25));
        clip.set_end_fades(Some(2.0), Some(1.5));
    };
    let levels = heard_and_drawn(set, 4.0);
    for (k, (heard, drawn)) in levels.iter().enumerate().filter(|(k, _)| !(k + 2).is_multiple_of(100)) {
        assert!((heard - drawn).abs() < 0.03, "at {}: {heard} heard, {drawn} drawn", (k + 2) as f64 / 100.0);
    }
    let rise = |x: f64| crate::model::fade_curve(x) as f32;
    let near = |at: usize, level: f32| assert!((levels[at - 2].0 - level).abs() < 0.03, "at {at}: {} for {level}", levels[at - 2].0);
    near(50, rise(0.25));
    near(110, rise(0.55) * rise(0.4));
    near(225, 1.0);
    near(350, rise(1.0 / 3.0));
}

#[test]
fn a_crossfade_with_nothing_to_play_before_the_cut_is_after_it() {
    let set = |clip: &mut crate::model::Clip| {
        let slices = clip.content.slices_mut();
        // The second one starts with the last of the file, backwards.
        let second = slices.cut(2.0, (0.0, 4.0)).unwrap();
        slices.flip(second);
        let first = slices.at(0.5).unwrap().id;
        assert_eq!((slices.crossfade(first, second, 1.0), slices.crossing(second)), (Some(1.0), (0.0, 1.0)));
    };
    let levels = heard_and_drawn(set, 4.0);
    for (k, (heard, drawn)) in levels.iter().enumerate() {
        assert!((heard - drawn).abs() < 0.03, "at {}: {heard} heard, {drawn} drawn", (k + 2) as f64 / 100.0);
    }
    let near = |at: usize, level: f32| assert!((levels[at - 2].0 - level).abs() < 0.03, "at {at}: {} for {level}", levels[at - 2].0);
    let both = 2.0 * crate::model::fade_curve(0.5) as f32;
    near(190, 1.0);
    near(250, both);
    near(310, 1.0);
}

#[test]
fn a_slices_gain_is_heard_and_drawn_on_top_of_its_clips_through_crossfades_and_loops() {
    let set = |clip: &mut crate::model::Clip| {
        let slices = clip.content.slices_mut();
        let after = slices.cut(1.0, (0.0, 2.0)).unwrap();
        let first = slices.at(0.5).unwrap().id;
        slices.crossfade(first, after, 0.5);
        slices.slip(after, 0.5);
        slices.crossfade(first, after, 0.5);
        clip.loop_region = Some((0.0, 2.0));
        assert!(clip.set_gain_db(None, 6.0) && clip.set_gain_db(Some(after), -12.0));
    };
    let levels = heard_and_drawn(set, 4.0);
    for (k, (heard, drawn)) in levels.iter().enumerate().filter(|(k, _)| (*k as i32 - 198).abs() > 2) {
        assert!((heard - drawn).abs() < 0.04, "at {}: {heard} heard, {drawn} drawn", (k + 2) as f64 / 100.0);
    }
    let near = |at: usize, db: f32| (levels[at - 2].0 - crate::model::gain::of_db(db)).abs() < 0.02;
    assert!(near(50, 6.0) && near(150, -6.0) && near(250, 6.0) && near(350, -6.0));
}

#[test]
fn slides_bend_the_note_they_belong_to() {
    let (mut project, keys, _) = synth_project();
    let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 8.0);
    if let crate::model::ClipContent::Midi(m) = &mut clip.content {
        let mut note = crate::model::Note::new(48, 0.0, 4.0, 0.9);
        note.slide = crate::model::ExpressionKind::Pitch.curve(&[(0.5, 0.0), (0.5, 12.0)]);
        m.add(note);
    }
    project.track_mut(keys).unwrap().clips.push(clip);
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let before = crossings(&capture(&mut rig, 0.9)[4800..]);
    capture(&mut rig, 0.3);
    let after = crossings(&capture(&mut rig, 0.6)[4800..]);
    assert!((after / before - 2.0).abs() < 0.15, "an octave slide doubles the pitch: {before} Hz then {after} Hz");
}

#[test]
fn mpe_bend_moves_only_the_note_on_its_channel() {
    let (project, keys, _) = synth_project();
    let pitch_of = |bend_channel: u8| {
        let mut live = LiveRig::new(&project, Some(keys), false);
        live.live.push(super::LiveEvent::Note { channel: 2, pitch: 48, velocity: 0.9 }).unwrap();
        live.live.push(super::LiveEvent::Bend { channel: bend_channel, value: 8192 + 8192 / 4 }).unwrap();
        live.rig.run(0.2);
        let played = live.played();
        (crossings(&capture(&mut live.rig, 0.5)), played.iter().filter_map(|p| p.expression.map(|e| e.1)).collect::<Vec<_>>())
    };
    let (unbent, none) = pitch_of(5);
    let (bent, bends) = pitch_of(2);
    assert!(none.is_empty());
    assert_eq!(bends, vec![12.0], "a quarter of the 48-semitone MPE range, reported for recording");
    assert!((bent / unbent - 2.0).abs() < 0.15, "{unbent} Hz then {bent} Hz");
}

#[test]
fn a_late_mix_holds_back_the_playhead_and_metronome() {
    let mut project = Project::empty();
    project.tempo = 120.0;
    project.settings.metronome = true;
    let mut rig = Rig::new();
    let latency = 2400; // 50 ms
    rig.sync_late(&project, latency);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let mut buf = vec![0f32; BLOCK * 2];
    let mut first = None;
    for block in 0..(1.0 * SR / BLOCK as f32) as usize {
        rig.renderer.process(&mut buf);
        if first.is_none()
            && let Some(i) = buf.iter().step_by(2).position(|x| x.abs() > 0.05)
        {
            first = Some((block * BLOCK + i) as f32 / SR);
        }
    }
    let first = first.expect("a click");
    assert!((first - 0.05).abs() < 0.002, "the first click comes with the late mix, at {first}");
    // The last buffer has only begun to play.
    let played = ((1.0 * SR / BLOCK as f32).floor() - 1.0) * BLOCK as f32 / SR;
    let heard = (played - 0.05) as f64 * 2.0;
    assert!((rig.playhead() - heard).abs() < 0.01, "the playhead shows what is heard: {} vs {heard}", rig.playhead());
}

#[test]
fn offline_renders_start_where_a_late_mix_is_heard() {
    let mut project = Project::empty();
    project.tempo = 120.0;
    project.settings.metronome = true;
    let mut snapshot = snapshot::build(&project, false, None, SR, &mut Default::default(), None, None, &mut HashSet::new());
    snapshot.latency = 2400;
    snapshot.click = snapshot::DelayLine::new(2400);
    let mut offline = super::offline::Offline::new(snapshot, SR, 0.0);
    let mut buf = vec![0f32; 4800 * 2];
    offline.render(&mut buf);
    let first = buf.iter().step_by(2).position(|x| x.abs() > 0.05).expect("a click");
    assert!(first < 48, "the first beat's click opens the render, at sample {first}");
}

#[test]
fn the_playhead_waits_for_the_device_to_play_its_buffer() {
    let mut project = Project::empty();
    project.tempo = 120.0;
    let mut rig = Rig::new();
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    rig.renderer.set_output_delay(4800); // the driver says 100 ms
    rig.run(1.0);
    let blocks = (1.0 * SR / BLOCK as f32).floor();
    let sounding = ((blocks - 1.0) * BLOCK as f32 / SR - 0.1) as f64 * 2.0;
    assert!((rig.playhead() - sounding).abs() < 0.01, "{} vs {sounding}", rig.playhead());
    assert_eq!(rig.shared.output_delay.load(Ordering::Relaxed), 4800);
}

#[test]
fn a_note_effects_picture_is_on_the_clock_its_notes_are_on() {
    let mut project = Project::demo();
    let index = project.tracks.iter().position(|t| t.name == "Chords").unwrap();
    let id = project.new_id();
    project.tracks[index].devices.insert(0, Device::create("Transpose", id).unwrap());
    // Stopped, where keys are played on a clock that isn't the playhead, and as the song plays.
    for playing in [false, true] {
        let mut live = LiveRig::new(&project, Some(project.tracks[index].id), playing);
        let (tx, mut seen) = rtrb::RingBuffer::new(1 << 16);
        live.rig.renderer.connect_flows(tx);
        live.rig.shared.taps[0].store(id.0, std::sync::atomic::Ordering::Relaxed);
        live.rig.run(1.0);
        live.note(35, 0.8);
        live.rig.run(0.2);
        let mut flow = super::note_fx::Flow::default();
        while let Ok((device, seen)) = seen.pop() {
            assert_eq!(device, id);
            flow.take(seen);
        }
        let [down, sounding] = flow.sounding();
        assert!(down & sounding & 1 << 35 != 0, "playing {playing}: {down:b} {sounding:b} at {}", flow.now);
    }
}

#[test]
fn live_chords_through_note_effects_keep_their_level_and_let_go() {
    for fx in [vec!["Key Filter", "Quantize"], vec!["Quantize", "Key Filter"]] {
        let mut project = Project::demo();
        let index = project.tracks.iter().position(|t| t.name == "Chords").unwrap();
        let keys = project.tracks[index].id;
        for (k, name) in fx.iter().enumerate() {
            let id = project.new_id();
            project.tracks[index].devices.insert(k, Device::create(name, id).unwrap());
        }
        let mut live = LiveRig::new(&project, Some(keys), false);
        let mut peaks = Vec::new();
        // Overlapping, out-of-scale and repeated chords, played while stopped.
        let chords: [&[u8]; 4] = [&[60, 64, 67], &[62, 65, 69], &[61, 64, 66], &[59, 63, 66]];
        for _ in 0..6 {
            let mut round = 0f32;
            for chord in chords {
                for p in chord {
                    live.note(*p, 0.8);
                }
                round = round.max(live.rig.run(0.25).0);
                for p in chord {
                    live.note(*p, 0.0);
                }
                live.rig.run(0.05);
            }
            peaks.push(round);
        }
        assert!(peaks.iter().all(|p| *p > peaks[0] * 0.7), "{fx:?}: the chords stay as loud: {peaks:?}");
        live.rig.run(2.0);
        assert!(live.rig.run(0.5).0 < 0.002, "{fx:?}: and nothing keeps sounding after them");
    }
}

#[test]
fn a_note_effect_switched_off_or_taken_away_ends_what_it_made_of_held_keys() {
    for take_away in [false, true] {
        let (mut project, keys, _) = synth_project();
        let id = project.new_id();
        let mut device = Device::create("Transpose", id).unwrap();
        device.params[0].value = device.params[0].normalize(7.0);
        project.track_mut(keys).unwrap().devices.insert(0, device);
        let mut live = LiveRig::new(&project, Some(keys), false);
        live.note(60, 0.8);
        assert!(live.rig.run(0.3).0 > 0.01);
        let track = project.track_mut(keys).unwrap();
        if take_away {
            track.devices.remove(0);
        } else {
            track.devices[0].enabled = false;
        }
        live.rig.sync(&project, false);
        live.rig.run(1.0);
        assert!(live.rig.run(0.2).0 < 1e-3, "taken away {take_away}: nothing sounds on");
        live.note(60, 0.0);
        live.note(62, 0.8);
        assert!(live.rig.run(0.3).0 > 0.01, "and what is played next does");
        live.note(62, 0.0);
        live.rig.run(1.0);
        assert!(live.rig.run(0.2).0 < 1e-3);
    }
}

#[test]
fn stopped_live_playing_hears_automation_at_the_playhead() {
    // A fade-out late in the song, as the demo has: playing live while stopped at the start must
    // not drift into it however long the transport stays stopped.
    let (mut project, keys, _) = synth_project();
    let master = project.master.id;
    let lane = project.master.ensure_lane(crate::model::ParamTarget::Volume);
    let unity = project.master.volume.normalize(0.0);
    project.master.automation[lane].points = vec![crate::model::AutomationPoint::new(8.0, unity), crate::model::AutomationPoint::new(12.0, 0.0)];
    let _ = master;
    let mut live = LiveRig::new(&project, Some(keys), false);
    let probe = |live: &mut LiveRig| {
        live.note(60, 0.8);
        let (peak, _) = live.rig.run(0.3);
        live.note(60, 0.0);
        live.rig.run(1.0);
        peak
    };
    let before = probe(&mut live);
    live.rig.run(10.0); // 20 beats at 120 bpm: past the whole fade
    let after = probe(&mut live);
    assert!(before > 0.05 && (after / before - 1.0).abs() < 0.1, "the note is as loud after waiting stopped: {before} then {after}");
}

#[test]
fn stretched_clips_fill_their_length_and_keep_or_change_pitch_by_mode() {
    use crate::model::{ClipContent, StretchMode};
    for (mode, expected) in [(StretchMode::Tonal, 440.0), (StretchMode::Repitch, 880.0), (StretchMode::Off, 440.0)] {
        let (mut project, mut rig) = audio_project(mode, None, crate::model::ClipKind::Audio);
        // At 120 BPM, a file taken to be at 60 plays twice as fast.
        if let ClipContent::Audio(m) = &mut project.tracks[0].clips[0].content {
            m.tempo = Some(60.0);
        }
        rig.sync(&project, false);
        let out = capture(&mut rig, 4.0);
        let body = &out[(1.3 * SR) as usize..(2.7 * SR) as usize];
        let f = crossings(body);
        assert!((f - expected).abs() < 4.0, "{mode:?}: {f} Hz");
        assert!(rms(body) > 0.2, "{mode:?}: rms {}", rms(body));
    }
}

#[test]
fn a_previewed_file_starts_on_the_songs_next_beat() {
    let mut project = Project::empty();
    project.tempo = 120.0;
    for (playing, wait) in [(true, 12000usize), (false, 0)] {
        let mut rig = Rig::new();
        rig.sync(&project, false);
        rig.commands.push(Command::Seek { beat: 0.5, seq: 1 }).ok();
        if playing {
            rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        }
        let ones = vec![0.5f32; 4800];
        let buffer = Arc::new(crate::audio_data::AudioBuffer::new(SR as u32, ones.clone(), ones));
        rig.commands.push(Command::PreviewLoop { buffer, frames: 9600, from: 0, sync: true }).ok();
        let out = capture(&mut rig, 1.0);
        let first = out.iter().position(|x| x.abs() > 0.25).expect("the preview plays");
        assert_eq!(first, wait, "playing {playing}");
        // It loops every 9600 frames, silent where the buffer ends.
        let at = |frame: usize| out[wait + frame];
        assert!(at(100) > 0.25 && at(4900) == 0.0 && at(9700) > 0.25, "playing {playing}");
    }
}

#[test]
fn the_previews_volume_is_heard_while_it_plays() {
    let mut rig = Rig::new();
    rig.sync(&Project::empty(), false);
    let halves = vec![0.5f32; 48000];
    let buffer = Arc::new(crate::audio_data::AudioBuffer::new(SR as u32, halves.clone(), halves));
    rig.commands.push(Command::PreviewLoop { buffer, frames: 48000, from: 0, sync: true }).ok();
    let loud = capture(&mut rig, 0.2);
    // Turned down 20 dB while it plays: it glides there within a few blocks, without a jump.
    rig.shared.preview_gain.0.store(0.1f32.to_bits(), Ordering::Relaxed);
    let turned = capture(&mut rig, 0.2);
    let (before, after) = (rms(&loud[4800..]), rms(&turned[4800..]));
    assert!((before - 0.5).abs() < 0.02 && (after - 0.05).abs() < 0.005, "{before} {after}");
    assert!(turned.windows(2).all(|w| (w[0] - w[1]).abs() < 0.01), "it glides");
}

#[test]
fn preview_loops_are_stretched_to_the_song_and_a_whole_grid_long() {
    use crate::session::{PreviewTake, Snap};
    // A 16 beat loop at 126 BPM in a 120 BPM song: slowed down, still 16 beats.
    let take = PreviewTake::new(Some(125.7), 16.0 * 60.0 / 126.0, 120.0, Snap::Grid(1.0));
    assert!((take.found.unwrap() - 126.0).abs() < 1e-9);
    assert!((take.speed - 120.0 / 126.0).abs() < 1e-9 && (take.beats - 16.0).abs() < 1e-9, "{take:?}");
    // A one-shot plays as it is, its loop rounded to the grid but never shorter than a step.
    let shot = PreviewTake::new(None, 0.3, 120.0, Snap::Grid(0.25));
    assert_eq!((shot.speed, shot.beats), (1.0, 0.5));
    assert_eq!(PreviewTake::new(None, 0.3, 120.0, Snap::Grid(4.0)).beats, 4.0);
    // Its sound keeps its pitch.
    let n = (SR * 2.0) as usize;
    let sine: Vec<f32> = (0..n).map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / SR).sin() * 0.5).collect();
    let source = crate::audio_data::AudioBuffer::new(SR as u32, sine.clone(), sine);
    for (mode, expected) in [(crate::model::StretchMode::Tonal, 440.0), (crate::model::StretchMode::Off, 550.0)] {
        let out = super::stretch::render_loop(&source, SR as u32, 1.25, 48000, mode);
        assert_eq!(out.len(), 48000);
        let f = crossings(&out.left[4800..43200]);
        assert!((f - expected).abs() < 4.0, "{mode:?}: {f} Hz");
        // And its level: stretched, it is no louder than the file.
        let ratio = rms(&out.left[4800..43200]) / rms(&source.left[4800..43200]);
        assert!((0.8..1.1).contains(&ratio), "{mode:?}: level {ratio}");
    }
}

#[test]
fn modulators_move_parameters_in_time_with_the_song() {
    use crate::model::{AutomationPoint, Modulator, ParamTarget};
    let (mut project, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    // Up for the second half of every two beats, turning the track all the way down there.
    let mut lfo = Modulator::new(2.0);
    lfo.points = vec![AutomationPoint::new(0.0, 0.0), AutomationPoint::new(1.0, 0.0), AutomationPoint::new(1.0, 1.0), AutomationPoint::new(2.0, 1.0)];
    lfo.set_amount(ParamTarget::Volume, -1.0);
    let id = project.new_id();
    let track = &mut project.tracks[0];
    let mut eq = Device::create("EQ", id).unwrap();
    eq.modulators.push(lfo);
    track.insert_device(eq);
    rig.sync(&project, false);
    let out = capture(&mut rig, 3.0);
    let s = |t: f32| (t * SR) as usize;
    let (loud, quiet) = (rms(&out[s(1.05)..s(1.45)]), rms(&out[s(1.55)..s(1.95)]));
    assert!(loud > 0.3 && quiet < loud / 20.0, "{loud} {quiet}");
    assert!(rms(&out[s(2.05)..s(2.45)]) > 0.3, "and up again the next cycle");
}

/// A Drum Machine on its own track, played live, with a Delay (only its echo, 400 ms on) in the
/// parallel chain on its Kick pad's output.
fn kick_echo_rig(echo_on: bool) -> LiveRig {
    use crate::model::{Branch, delay};
    let mut project = Project::empty();
    project.tempo = 120.0;
    let drums = project.add_track("Drums");
    let id = project.new_id();
    let index = project.track_index(drums).unwrap();
    project.tracks[index].devices.push(Device::create("Drum Machine", id).unwrap());
    let mut echo = Device::create("Delay", project.new_id()).unwrap();
    for (param, value) in [(delay::SYNC, 0.0), (delay::TIME, 400.0), (delay::FEEDBACK, 0.0), (delay::MIX, 100.0)] {
        echo.params[param].value = echo.params[param].normalize(value);
    }
    echo.enabled = echo_on;
    project.tracks[index].insert_in_chain(echo, Some(Branch { source: id, output: 0 }), 0);
    LiveRig::new(&project, Some(drums), false)
}

#[test]
fn a_parallel_chain_processes_only_its_own_output() {
    let mut live = kick_echo_rig(true);
    live.note(36, 1.0);
    let kick = capture(&mut live.rig, 0.6);
    let ms = |m: f32| (m / 1000.0 * SR) as usize;
    assert!(rms(&kick[..ms(300.0)]) < 1e-4, "the kick goes only through its echo: {}", rms(&kick[..ms(300.0)]));
    assert!(rms(&kick[ms(400.0)..ms(500.0)]) > 0.01, "and comes back 400 ms on");
    let mut live = kick_echo_rig(true);
    live.note(42, 1.0);
    let hat = capture(&mut live.rig, 0.2);
    assert!(rms(&hat[..ms(60.0)]) > 0.01, "a hat on another output plays at once");
    let mut live = kick_echo_rig(false);
    live.note(36, 1.0);
    let dry = capture(&mut live.rig, 0.2);
    assert!(rms(&dry[..ms(100.0)]) > 0.01, "with the echo off its output passes as it is");
}

/// A Drum Machine through a Band Split (two bands, 1 kHz apart) with a Delay (its echo only, 400 ms
/// on) in the chain on the high band, or nothing in it.
fn split_rig(echo_high: bool) -> LiveRig {
    use crate::model::{Branch, delay, split};
    let mut project = Project::empty();
    project.tempo = 120.0;
    let drums = project.add_track("Drums");
    let index = project.track_index(drums).unwrap();
    let machine = project.new_id();
    project.tracks[index].devices.push(Device::create("Drum Machine", machine).unwrap());
    let splitter = project.new_id();
    let mut bands = Device::create("Band Split", splitter).unwrap();
    for (param, value) in [(split::BANDS, 0.0), (split::crossover(0), 1000.0)] {
        bands.params[param].value = bands.params[param].normalize(value);
    }
    project.tracks[index].devices.push(bands);
    if echo_high {
        let mut echo = Device::create("Delay", project.new_id()).unwrap();
        for (param, value) in [(delay::SYNC, 0.0), (delay::TIME, 400.0), (delay::FEEDBACK, 0.0), (delay::MIX, 100.0)] {
            echo.params[param].value = echo.params[param].normalize(value);
        }
        project.tracks[index].insert_in_chain(echo, Some(Branch { source: splitter, output: 1 }), 0);
    }
    LiveRig::new(&project, Some(drums), false)
}

#[test]
fn a_band_split_sends_each_band_through_its_own_chain() {
    let ms = |m: f32| (m / 1000.0 * SR) as usize;
    let first = |echo: bool, note: u8| {
        let mut live = split_rig(echo);
        live.note(note, 1.0);
        let out = capture(&mut live.rig, 0.6);
        (rms(&out[..ms(150.0)]), rms(&out[ms(400.0)..ms(550.0)]))
    };
    let (hat, _) = first(false, 42);
    let (hat_now, hat_later) = first(true, 42);
    assert!(hat > 0.01, "with nothing in its chains the split passes the hat: {hat}");
    assert!(hat_now < hat * 0.25, "the hat is high, so it waits for the echo: {hat_now} against {hat}");
    assert!(hat_later > hat * 0.5, "and comes back 400 ms on: {hat_later}");
    let (kick, _) = first(false, 36);
    let (kick_now, _) = first(true, 36);
    assert!(kick_now > kick * 0.6, "the kick is low and plays at once: {kick_now} against {kick}");
}

/// A track playing `pitch` on every beat through `instrument` (with `edits`, in its units) and an
/// Audio Layer, its layers turned down and panned apart: a Reverb on one layer, an EQ and a Delay on
/// the other.
fn layered(project: &mut Project, instrument: &str, edits: &[(usize, f32)], pitch: u8) -> Uid {
    use crate::model::{Branch, ClipContent, ClipKind, Note};
    let t = project.add_track(instrument);
    let mut beat = project.new_clip(ClipKind::Midi, 0.0, 16.0);
    if let ClipContent::Midi(m) = &mut beat.content {
        for b in 0..16 {
            m.add(Note::new(pitch, b as f64, 0.25, 1.0));
        }
    }
    let (synth, layer) = (project.new_id(), project.new_id());
    let (reverb, eq, delay) = (project.new_id(), project.new_id(), project.new_id());
    let mut device = Device::create(instrument, synth).unwrap();
    for (i, v) in edits {
        device.params[*i].value = device.params[*i].normalize(*v);
    }
    let mut layers = Device::create("Audio Layer", layer).unwrap();
    for (i, v) in [(crate::model::layer::MIX.level(0), -11.4), (crate::model::layer::MIX.pan(0), -36.1), (crate::model::layer::MIX.level(1), -11.4), (crate::model::layer::MIX.pan(1), 38.9)] {
        layers.params[i].value = layers.params[i].normalize(v);
    }
    let track = project.track_mut(t).unwrap();
    track.clips.push(beat);
    track.devices.push(device);
    track.devices.push(layers);
    track.insert_in_chain(Device::create("Reverb", reverb).unwrap(), Some(Branch { source: layer, output: 0 }), 0);
    track.insert_in_chain(Device::create("EQ", eq).unwrap(), Some(Branch { source: layer, output: 1 }), 0);
    track.insert_in_chain(Device::create("Delay", delay).unwrap(), Some(Branch { source: layer, output: 1 }), 1);
    t
}

#[test]
fn a_utility_turns_a_track_down_and_pans_it_as_its_own_fader_does() {
    use crate::model::utility;
    let demo = |by_device: bool| {
        let mut project = Project::demo();
        // What another track keys hears it before its fader but after its devices.
        for track in &mut project.tracks {
            track.devices.retain(|d| d.sidechain.is_none());
        }
        for id in project.tracks.iter().filter(|t| !t.group).map(|t| t.id).collect::<Vec<_>>() {
            let device = project.new_id();
            let track = project.track_mut(id).unwrap();
            track.automation.clear();
            let (db, pan) = (track.volume.normalize(-9.0), track.pan.normalize(-35.0));
            (track.volume.value, track.pan.value) = (track.volume.normalize(0.0), track.pan.normalize(0.0));
            if by_device {
                let mut device = Device::create("Utility", device).unwrap();
                for (i, v) in [(utility::GAIN, -9.0), (utility::PAN, -35.0)] {
                    device.params[i].value = device.params[i].normalize(v);
                }
                track.insert_device(device);
            } else {
                (track.volume.value, track.pan.value) = (db, pan);
            }
        }
        let mut rig = Rig::new();
        rig.sync(&project, false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        capture(&mut rig, 3.0)
    };
    let (fader, device) = (demo(false), demo(true));
    let most = fader.iter().zip(&device).skip((0.05 * SR) as usize).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
    assert!(rms(&fader) > 0.01 && most < 1e-5, "{most} apart under {}", rms(&fader));
}

#[test]
fn a_duplicated_track_inverted_cancels_the_original() {
    use crate::model::{drum, kick, poly};
    let cases: [(&str, Vec<(usize, f32)>, u8); 4] = [
        // A noise click.
        ("Kick Synth", vec![(kick::CLICK_TYPE, 0.0), (kick::CLICK_LEVEL, 80.0), (kick::VARIATION, 0.0)], 36),
        // A silent zap click, partials and both drives.
        ("Kick Synth", vec![(kick::CLICK_TYPE, 3.0), (kick::CLICK_LEVEL, 0.0), (kick::HARMONICS, 60.0), (kick::SUB_DRIVE_TYPE, 2.0), (kick::SUB_MIX, 50.0), (kick::DRIVE_TYPE, 3.0), (kick::DRIVE, 45.0)], 36),
        ("Drum Synth", vec![(drum::NOISE_LEVEL, 80.0), (drum::WIDTH, 60.0)], 38),
        // Unison phases and the chorus.
        ("Polysynth", vec![(poly::osc(0, poly::UNISON), 4.0), (poly::CHORUS, 60.0)], 60),
    ];
    for (instrument, edits, pitch) in cases {
        let mut project = Project::empty();
        project.tempo = 120.0;
        let original = layered(&mut project, instrument, &edits, pitch);
        let mut rig = Rig::new();
        rig.sync(&project, false);
        // The original plays a while on its own (its noise and sweeps moving on), then its tails die
        // away with the song stopped.
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        rig.run(1.3);
        rig.commands.push(Command::Pause).ok();
        rig.run(8.0);
        rig.commands.push(Command::Seek { beat: 0.0, seq: 1 }).ok();
        let copy = project.duplicate_tracks(&[original])[0];
        project.track_mut(copy).unwrap().invert = true;
        rig.sync(&project, false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        let out = capture(&mut rig, 2.0);
        let left = rms(&out[(0.1 * SR) as usize..]);
        let mut alone = project.clone();
        alone.tracks.retain(|t| t.id == original);
        let mut rig = Rig::new();
        rig.sync(&alone, false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        let one = rms(&capture(&mut rig, 2.0)[(0.1 * SR) as usize..]);
        assert!(one > 0.01, "{instrument}: the track plays: {one}");
        assert!(left < one * 1e-4, "{instrument}: its copy inverted leaves nothing: {left} against {one}");
    }
}

#[test]
fn scope_devices_pass_their_sound_on_and_send_it_over_the_window() {
    use super::scope::{SUM, Traces};
    // A beat, sample by sample.
    const BUCKETS: usize = 24000;
    let mut project = Project::empty();
    project.tempo = 120.0;
    let a = layered(&mut project, "Kick Synth", &[], 36);
    let b = layered(&mut project, "Drum Synth", &[], 38);
    let play = |project: &Project, window: f64| {
        let mut rig = Rig::new();
        let (tx, mut rx) = rtrb::RingBuffer::new(1 << 18);
        rig.renderer.connect_scopes(tx);
        rig.shared.scope_buckets.store(BUCKETS as u32, Ordering::Relaxed);
        rig.shared.scope_window.store(window.to_bits(), Ordering::Relaxed);
        rig.sync(project, false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        let out = capture(&mut rig, 1.0);
        let mut traces = Traces::default();
        traces.set_window(window, BUCKETS);
        while let Ok(p) = rx.pop() {
            traces.take(p);
        }
        traces.add_up(project.tracks.iter().flat_map(|t| &t.devices).filter(|d| d.name == "Scope").map(|d| d.id));
        traces.settle(crate::audio_data::Band::Full, 0.5);
        (out, traces)
    };
    let (dry, _) = play(&project, 1.0);
    let mut scoped = project.clone();
    let ids: Vec<Uid> = [a, b]
        .into_iter()
        .map(|t| {
            let id = scoped.new_id();
            scoped.track_mut(t).unwrap().devices.push(Device::create("Scope", id).unwrap());
            id
        })
        .collect();
    let (out, traces) = play(&scoped, 1.0);
    assert_eq!(out, dry, "the sound goes on as it came");
    for id in ids.iter().chain([&SUM]) {
        let line = traces.lines.get(id).unwrap_or_else(|| panic!("{id:?} sent nothing"));
        let range = line.swing();
        assert!(range > 0.05, "{id:?} drew its sound: {range}");
    }
    // Each hit falls at the window's start: a beat long, on the beat.
    let start = |line: &super::scope::Trace| line.columns([0.0, 1.0 / 16.0], 1)[0].into_iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(start(&traces.lines[&ids[0]]) > 0.05, "the kick at the window's start");
    let (_, idle) = play(&scoped, 0.0);
    assert!(idle.lines.is_empty(), "with no panel showing it, nothing is sent");
}

/// Stopping leaves what was played in the Scope to be looked at closer, and a note played after that
/// still draws.
#[test]
fn a_stopped_song_stays_in_the_scope_until_something_sounds() {
    let mut project = Project::empty();
    project.tempo = 120.0;
    let track = layered(&mut project, "Kick Synth", &[], 36);
    let id = project.new_id();
    project.track_mut(track).unwrap().devices.push(Device::create("Scope", id).unwrap());
    let mut live = LiveRig::new(&project, Some(track), false);
    let (tx, mut rx) = rtrb::RingBuffer::new(1 << 18);
    live.rig.renderer.connect_scopes(tx);
    live.rig.shared.scope_buckets.store(24000, Ordering::Relaxed);
    live.rig.shared.scope_window.store(1f64.to_bits(), Ordering::Relaxed);
    let mut sent = |live: &mut LiveRig, seconds: f32| {
        capture(&mut live.rig, seconds);
        let mut count = 0;
        while rx.pop().is_ok() {
            count += 1;
        }
        count
    };
    live.rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    assert!(sent(&mut live, 0.1) > 4500, "the device's sound while it plays");
    live.rig.commands.push(Command::Pause).ok();
    let after = sent(&mut live, 2.0);
    assert!(after <= BLOCK, "neither what rings on nor the silence after goes over it: {after}");
    live.note(36, 0.9);
    let key = sent(&mut live, 0.1);
    assert!(key > 3500, "a key played does: {key}");
}

/// A track whose clip of a click goes round every `round` beats from the start of the song.
fn clicking(round: f64, tempo: f64) -> (Project, Rig) {
    let (mut project, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    project.tempo = tempo;
    let clip = &mut project.tracks[0].clips[0];
    (clip.start, clip.length, clip.loop_region) = (0.0, 64.0, Some((0.0, round)));
    let mut click = vec![0f32; (SR * 0.5) as usize];
    click[100..400].iter_mut().enumerate().for_each(|(i, x)| *x = 0.5 - i as f32 / 600.0);
    let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
    media.insert_audio(std::path::Path::new("/virtual/sine.wav"), crate::audio_data::AudioBuffer::new(SR as u32, click.clone(), click));
    rig.media = Some(media);
    (project, rig)
}

/// The sample each click starts at.
fn clicks(out: &[f32]) -> Vec<usize> {
    (1..out.len()).filter(|i| out[*i] > 0.2 && out[i - 1] < 0.02).collect()
}

#[test]
fn a_loop_of_a_beat_stays_in_time_however_often_it_comes_round() {
    for tempo in [120.0, 133.0, 97.3] {
        let (project, mut rig) = clicking(1.0, tempo);
        rig.sync(&project, false);
        let out = capture(&mut rig, 60.0 / tempo as f32 * 48.0);
        let at = clicks(&out);
        assert!(at.len() >= 46, "{}", at.len());
        let beat = SR as f64 * 60.0 / tempo;
        for at in at {
            let k = (at as f64 / beat).round();
            let off = at as f64 - 100.0 - k * beat;
            assert!(off.abs() <= 1.0, "at {tempo}, round {k}: {off} samples off");
        }
    }
    // One that isn't a note value comes later and later, as one was reported: turned on, it is fitted.
    let (mut project, mut rig) = clicking(1.0054, 120.0);
    let clip = &mut project.tracks[0].clips[0];
    (clip.length, clip.loop_region) = (1.0054, None);
    clip.set_looping(true, Some(4.0));
    assert_eq!((clip.length, clip.loop_region), (1.0, Some((0.0, 1.0))));
    clip.length = 32.0;
    rig.sync(&project, false);
    let at = clicks(&capture(&mut rig, 12.0));
    assert!(at.contains(&(100 + 20 * 24000)), "{at:?}");
}

#[test]
fn the_scope_draws_every_device_where_in_the_song_it_sounds_however_late() {
    use super::scope::{SUM, Traces};
    use crate::model::{Branch, layer};
    // A beat, sample by sample.
    const BUCKETS: usize = 24000;
    let (mut project, mut rig) = clicking(1.0, 120.0);
    let track = project.tracks[0].id;
    let clip = project.tracks[0].clips[0].clone();
    let layers = project.new_id();
    let mut device = Device::create("Audio Layer", layers).unwrap();
    device.params[layer::MIX.level(0)].value = 1.0;
    project.tracks[0].devices.push(device);
    // One in a layer behind what is late, one in the layer beside, one after both; and on another track.
    late(&mut project, track, 10);
    project.tracks[0].devices.last_mut().unwrap().branch = Some(Branch { source: layers, output: 0 });
    let mut scopes = Vec::new();
    for output in [Some(0), Some(1), None] {
        let id = project.new_id();
        project.tracks[0].insert_in_chain(Device::create("Scope", id).unwrap(), output.map(|output| Branch { source: layers, output }), 99);
        scopes.push(id);
    }
    late(&mut project, track, 5);
    let other = project.add_track("Other");
    let id = project.new_id();
    project.track_mut(other).unwrap().clips.push(crate::model::Clip { id, ..clip });
    let id = project.new_id();
    project.track_mut(other).unwrap().devices.push(Device::create("Scope", id).unwrap());
    scopes.push(id);
    let (tx, mut rx) = rtrb::RingBuffer::new(1 << 18);
    rig.renderer.connect_scopes(tx);
    rig.shared.scope_buckets.store(BUCKETS as u32, Ordering::Relaxed);
    rig.shared.scope_window.store(1f64.to_bits(), Ordering::Relaxed);
    rig.sync(&project, false);
    let mut traces = Traces::default();
    traces.set_window(1.0, BUCKETS);
    for _ in 0..10 {
        capture(&mut rig, 1.0);
        while let Ok(p) = rx.pop() {
            traces.take(p);
        }
    }
    let all = [0.0, 1.0];
    traces.add_up(scopes.iter().copied());
    traces.settle(crate::audio_data::Band::Full, 0.5);
    // The click is 100 samples in, ten to a column, and nothing before it.
    for id in scopes.iter().chain([&SUM]) {
        let line = traces.lines[id].columns(all, BUCKETS / 10);
        let from = line.iter().position(|v| v[1] > 0.05);
        assert!(from.is_some_and(|from| (9..=11).contains(&from)), "{id:?} starts at {from:?}");
    }
    // In every band of it too, each is at its highest where the others are.
    for band in crate::audio_data::Band::ALL {
        traces.settle(band, 0.5);
        let top = |id: &Uid| traces.lines[id].columns(all, BUCKETS).into_iter().enumerate().fold((0, 0f32), |top, (k, v)| if v[1] > top.1 { (k, v[1]) } else { top });
        let (at, most) = top(&SUM);
        for id in &scopes {
            assert!(top(id).0.abs_diff(at) <= 1, "{band:?}: {id:?} is highest at {}, the sum at {at}", top(id).0);
        }
        let added: f32 = scopes.iter().map(|id| top(id).1).sum();
        assert!((most - added).abs() < 0.05 * added, "{band:?}: added up they are on top of each other: {most} of {added}");
    }
}

/// Both channels, apart.
fn capture_stereo(rig: &mut Rig, seconds: f32) -> (Vec<f32>, Vec<f32>) {
    let mut buf = vec![0f32; BLOCK * 2];
    let (mut l, mut r) = (Vec::new(), Vec::new());
    for _ in 0..(seconds * SR / BLOCK as f32) as usize {
        rig.renderer.process(&mut buf);
        l.extend(buf.chunks_exact(2).map(|f| f[0]));
        r.extend(buf.chunks_exact(2).map(|f| f[1]));
    }
    (l, r)
}

/// A track with an Instrument Layer of two layers, set as `layers` gives them (level in dB, pan),
/// with a Polysynth in the chains of those `played`.
fn instrument_layers(layers: [(f32, f32); 2], played: &[usize]) -> (Project, Uid) {
    use crate::model::{Branch, layer};
    let mut project = Project::empty();
    project.tempo = 120.0;
    let keys = project.add_track("Keys");
    let index = project.track_index(keys).unwrap();
    let id = project.new_id();
    let mut device = Device::create("Instrument Layer", id).unwrap();
    for (k, (level, pan)) in layers.into_iter().enumerate() {
        for (param, value) in [(layer::MIX.level(k), level), (layer::MIX.pan(k), pan)] {
            device.params[param].value = device.params[param].normalize(value);
        }
    }
    project.tracks[index].devices.push(device);
    for k in played {
        let synth = Device::create("Polysynth", project.new_id()).unwrap();
        project.tracks[index].insert_in_chain(synth, Some(Branch { source: id, output: *k }), 0);
    }
    (project, keys)
}

#[test]
fn an_instrument_layer_plays_the_notes_into_each_layers_instrument_at_its_level_and_pan() {
    let play = |layers, played: &[usize]| {
        let (project, keys) = instrument_layers(layers, played);
        let mut live = LiveRig::new(&project, Some(keys), false);
        live.note(60, 0.9);
        let (l, r) = capture_stereo(&mut live.rig, 0.3);
        (rms(&l), rms(&r))
    };
    let (one, _) = play([(0.0, 0.0); 2], &[0]);
    let (both, _) = play([(0.0, 0.0); 2], &[0, 1]);
    assert!(one > 0.01, "a layer's instrument plays the track's notes: {one}");
    assert!((both / one - 2.0).abs() < 0.1, "two like layers add up: {both} against {one}");
    let (quiet, _) = play([(0.0, 0.0), (-60.0, 0.0)], &[0, 1]);
    assert!((quiet / one - 1.0).abs() < 0.05, "a layer at its lowest level is silent: {quiet} against {one}");
    let (half, _) = play([(-6.0, 0.0), (-60.0, 0.0)], &[0, 1]);
    assert!((half / one - 0.5).abs() < 0.03, "and the level weighs each layer: {half} against {one}");
    let (left, right) = play([(0.0, -100.0), (-60.0, 0.0)], &[0, 1]);
    assert!(left > one && right < 1e-4, "panned hard left, it plays on the left only: {left} {right}");
    let (none, _) = play([(0.0, 0.0); 2], &[]);
    assert!(none < 1e-5, "with no instrument in its layers it plays nothing: {none}");
}

/// A Polysynth through an Audio Layer of two layers (levels in dB), with a Delay (its echo only,
/// 400 ms on) in the second layer's chain, or nothing in it.
fn audio_layer_rig(levels: [f32; 2], echo: bool) -> LiveRig {
    use crate::model::{Branch, delay, layer};
    let (mut project, keys, _) = synth_project();
    let index = project.track_index(keys).unwrap();
    let id = project.new_id();
    let mut device = Device::create("Audio Layer", id).unwrap();
    for (k, level) in levels.into_iter().enumerate() {
        device.params[layer::MIX.level(k)].value = device.params[layer::MIX.level(k)].normalize(level);
    }
    project.tracks[index].devices.push(device);
    if echo {
        let mut fx = Device::create("Delay", project.new_id()).unwrap();
        for (param, value) in [(delay::SYNC, 0.0), (delay::TIME, 400.0), (delay::FEEDBACK, 0.0), (delay::MIX, 100.0)] {
            fx.params[param].value = fx.params[param].normalize(value);
        }
        project.tracks[index].insert_in_chain(fx, Some(Branch { source: id, output: 1 }), 0);
    }
    LiveRig::new(&project, Some(keys), false)
}

#[test]
fn an_audio_layer_gives_each_layer_its_input_and_mixes_them_at_their_levels() {
    let ms = |m: f32| (m / 1000.0 * SR) as usize;
    let play = |levels, echo| {
        let mut live = audio_layer_rig(levels, echo);
        live.note(60, 0.9);
        let first = capture(&mut live.rig, 0.15);
        live.note(60, 0.0);
        let out = capture(&mut live.rig, 0.6);
        (rms(&first[ms(20.0)..]), rms(&out[ms(400.0)..ms(500.0)]))
    };
    let (one, _) = play([0.0, -60.0], false);
    let (both, _) = play([0.0, 0.0], false);
    assert!(one > 0.01, "a layer passes its input: {one}");
    assert!((both / one - 2.0).abs() < 0.05, "with no chains the layers add up: {both} against {one}");
    let (now, later) = play([0.0, 0.0], true);
    assert!((now / one - 1.0).abs() < 0.05, "the layer with an echo in its chain waits for it: {now} against {one}");
    assert!(later > one * 0.3, "and comes back 400 ms on: {later}");
}

#[test]
fn a_device_reports_what_it_hears_with_the_song_stopped_and_then_falls_quiet() {
    let (mut project, keys, _) = synth_project();
    let comp = project.new_id();
    let index = project.track_index(keys).unwrap();
    project.tracks[index].devices.push(Device::create("Compressor", comp).unwrap());
    let mut live = LiveRig::new(&project, Some(keys), false);
    let (probes_tx, mut probes) = rtrb::RingBuffer::new(4096);
    live.rig.renderer.connect_probes(probes_tx);
    let count = |probes: &mut rtrb::Consumer<(Uid, super::Probe)>| {
        let mut n = 0;
        while let Ok((id, _)) = probes.pop() {
            assert_eq!(id, comp);
            n += 1;
        }
        n
    };
    live.rig.run(0.3);
    assert_eq!(count(&mut probes), 0, "silence, stopped: nothing to show");
    live.note(60, 0.9);
    live.rig.run(0.3);
    assert!(count(&mut probes) > 10, "a note played live shows while stopped");
    live.note(60, 0.0);
    live.rig.run(3.0);
    count(&mut probes);
    live.rig.run(0.5);
    assert_eq!(count(&mut probes), 0, "and once it has died away the device falls quiet");
}

/// The devices of a track whose clip is muted rest while the song plays, and the app is told so; a note
/// has them all run, and once that has died away they rest again.
#[test]
fn devices_with_nothing_to_play_rest_and_say_so() {
    let mut project = Project::empty();
    let track = project.add_track("Keys");
    let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 32.0);
    if let crate::model::ClipContent::Midi(m) = &mut clip.content {
        m.add(crate::model::Note::new(60, 0.0, 32.0, 0.8));
    }
    clip.muted = true;
    project.track_mut(track).unwrap().clips.push(clip);
    let mut chain = HashSet::new();
    for (name, preset) in [("Polysynth", "Keys"), ("Chorus", "Ensemble"), ("Beat Repeat", "Backwards Answer"), ("Time", "Half Speed")] {
        let id = project.new_id();
        let mut device = Device::create(name, id).unwrap();
        crate::presets::built_in(name).iter().find(|p| p.name == preset).unwrap().apply(&mut device);
        project.track_mut(track).unwrap().devices.push(device);
        chain.insert(id);
    }
    let mut live = LiveRig::new(&project, Some(track), false);
    let (tx, mut rx) = rtrb::RingBuffer::new(64);
    live.rig.renderer.connect_rests(tx);
    let mut resting = HashSet::new();
    let mut told = |resting: &mut HashSet<Uid>| while let Ok((id, rests)) = rx.pop() {
        if rests { resting.insert(id) } else { resting.remove(&id) };
    };
    live.rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    live.rig.run(4.0);
    told(&mut resting);
    assert_eq!(resting, chain, "all of them rest while the song plays");
    live.note(60, 0.9);
    live.rig.run(0.5);
    told(&mut resting);
    assert!(resting.is_empty(), "a note has them all run: {resting:?}");
    live.note(60, 0.0);
    live.rig.run(25.0);
    told(&mut resting);
    assert_eq!(resting, chain, "and after it they rest again");
}

/// A project whose first track has a clip of `kind` on the timeline sounding low (a 220 Hz file, or
/// A2 on its Polysynth) all through, and a slot of `kind` sounding high (880 Hz, A5), two beats long;
/// with the files for both in the rig.
fn launcher_project(kind: crate::model::ClipKind) -> (Project, Rig) {
    use crate::model::{ClipContent, ClipKind, Note};
    let mut project = Project::empty();
    project.tempo = 120.0;
    let t = project.add_track("Launched");
    let index = project.track_index(t).unwrap();
    if kind == ClipKind::Midi {
        let id = project.new_id();
        project.tracks[index].devices.push(Device::create("Polysynth", id).unwrap());
    }
    let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
    let sound = |clip: &mut crate::model::Clip, hz: f32, pitch: u8, media: &mut crate::media_cache::MediaCache| match &mut clip.content {
        ClipContent::Midi(m) => {
            m.add(Note::new(pitch, 0.0, clip.length, 0.9));
        }
        ClipContent::Audio(m) | ClipContent::Video(m) => {
            let path = std::path::PathBuf::from(format!("/virtual/{hz}.wav"));
            let n = (SR * 10.0) as usize;
            let sine: Vec<f32> = (0..n).map(|i| (std::f32::consts::TAU * hz * i as f32 / SR).sin() * 0.5).collect();
            media.insert_audio(&path, crate::audio_data::AudioBuffer::new(SR as u32, sine.clone(), sine));
            m.path = Some(path);
        }
        ClipContent::Animation(_) => {}
    };
    let mut low = project.new_clip(kind, 0.0, 16.0);
    sound(&mut low, 220.0, 45, &mut media);
    project.tracks[index].clips.push(low);
    let mut high = project.new_clip(kind, 0.0, 2.0);
    sound(&mut high, 880.0, 81, &mut media);
    project.set_slot(t, 0, high);
    let mut rig = Rig::new();
    rig.media = Some(media);
    (project, rig)
}

#[test]
fn a_track_plays_its_launched_slot_in_place_of_its_clips() {
    use crate::launch::Launch;
    use crate::model::ClipKind;
    for kind in [ClipKind::Midi, ClipKind::Audio, ClipKind::Video] {
        let (project, mut rig) = launcher_project(kind);
        let track = project.tracks[0].id;
        // Launched at beat 1 while the song plays: it comes in at bar 2 (beat 4, 2 s), then is
        // stopped at bar 3 (beat 8, 4 s).
        let mut launch = Launch::default();
        let mut transport = crate::session::Transport::default();
        transport.playing = true;
        transport.playhead = 1.0;
        launch.advance(&project, &mut transport);
        launch.launch(&project, &mut transport, track, 0);
        transport.playhead = 4.5;
        launch.advance(&project, &mut transport);
        launch.stop(&project, &transport, track);
        let heard = crate::launch::heard(&project, &launch.heard_clips(&project, &transport), false);
        rig.sync(&heard, false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        let out = capture(&mut rig, 6.0);
        let part = |a: f32, b: f32| &out[(a * SR) as usize..(b * SR) as usize];
        let (before, slot, after) = (crossings(part(0.3, 1.9)), crossings(part(2.1, 3.9)), crossings(part(4.3, 5.9)));
        assert!(before < 400.0 && after < 400.0, "{kind:?}: the timeline before and after: {before} {after}");
        assert!(slot > 700.0, "{kind:?}: the slot in its place, the timeline silent: {slot}");
        // Nothing of the low sound under it: averaged over two of the high one's periods, which
        // takes that away, nothing is left.
        let low = |signal: &[f32]| -> Vec<f32> { signal.windows(109).step_by(7).map(|w| w.iter().sum::<f32>() / 109.0).collect() };
        let (under, alone) = (rms(&low(part(2.1, 3.9))), rms(&low(part(0.3, 1.9))));
        assert!(under < 0.1 * alone, "{kind:?}: the timeline is silent while the slot plays: {under} of {alone}");
        // Over and over: the second time round as the first.
        let (first, second) = (rms(part(2.1, 2.9)), rms(part(3.1, 3.9)));
        assert!(first > 0.05 && (first - second).abs() < 0.2 * first, "{kind:?}: {first} {second}");
        // The other way: nothing launched, the timeline throughout.
        let (project, mut rig) = launcher_project(kind);
        rig.sync(&project, false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        let out = capture(&mut rig, 4.0);
        assert!(crossings(&out[(2.1 * SR) as usize..(3.9 * SR) as usize]) < 400.0, "{kind:?}");
    }
}

#[test]
fn the_launcher_plays_alone_without_the_timeline_or_its_automation() {
    use crate::launch::Launch;
    use crate::model::{AutomationPoint, ClipKind, ParamTarget};
    for kind in [ClipKind::Midi, ClipKind::Audio, ClipKind::Video] {
        // The low sound on a track of its own, the launched track holding only its slot, which
        // goes through a Transient Shaper.
        let (mut base, _) = launcher_project(kind);
        let mut low = base.tracks[0].clips.remove(0);
        let other = base.add_track("Timeline");
        let index = base.track_index(other).unwrap();
        if kind == ClipKind::Midi {
            let id = base.new_id();
            base.tracks[index].devices.push(Device::create("Polysynth", id).unwrap());
            // A note on every beat, so there are some to play after the stop.
            low = base.new_clip(kind, 0.0, 16.0);
            if let crate::model::ClipContent::Midi(m) = &mut low.content {
                for beat in 0..16 {
                    m.add(crate::model::Note::new(45, beat as f64, 1.0, 0.9));
                }
            }
        }
        base.tracks[index].clips.push(low);
        let shaper = base.new_id();
        base.tracks[0].insert_device(Device::create("Transient Shaper", shaper).unwrap());
        // The master fades out over beat 3 (silent by 2 s), and the shaper's output is turned down
        // 24 dB all through.
        let mut automated = base.clone();
        let lane = automated.master.ensure_lane(ParamTarget::Volume);
        let unity = automated.master.volume.normalize(0.0);
        automated.master.automation[lane].points = vec![AutomationPoint::new(3.0, unity), AutomationPoint::new(4.0, 0.0)];
        let output = ParamTarget::Device { device: shaper, param: 2 };
        let lane = automated.tracks[0].ensure_lane(output);
        automated.tracks[0].automation[lane].points = vec![AutomationPoint::new(0.0, 0.0)];
        // Launched at beat 1 while the song plays: it comes in at bar 2 (beat 4, 2 s), then is
        // stopped at bar 3 (beat 8, 4 s).
        let play = |project: &Project| {
            let (_, mut rig) = launcher_project(kind);
            let track = project.tracks[0].id;
            let mut launch = Launch::default();
            let mut transport = crate::session::Transport::default();
            transport.playing = true;
            transport.playhead = 1.0;
            launch.advance(project, &mut transport);
            launch.launch(project, &mut transport, track, 0);
            transport.playhead = 4.5;
            launch.advance(project, &mut transport);
            launch.stop(project, &transport, track);
            rig.sync(&crate::launch::heard(project, &launch.heard_clips(project, &transport), false), false);
            rig.commands.push(Command::Play { count_in: 0.0 }).ok();
            capture(&mut rig, 6.0)
        };
        let part = |out: &[f32], a: f32, b: f32| out[(a * SR) as usize..(b * SR) as usize].to_vec();
        let low = |signal: &[f32]| -> Vec<f32> { signal.windows(109).step_by(7).map(|w| w.iter().sum::<f32>() / 109.0).collect() };
        // No automation: the other track's timeline before, nothing of it under the slot, and it
        // sounds again after the stop.
        let out = play(&base);
        let (before, slot, after) = (part(&out, 0.3, 1.9), part(&out, 2.1, 3.9), part(&out, 4.3, 5.9));
        assert!(crossings(&before) < 400.0 && crossings(&after) < 400.0, "{kind:?}: the timeline before and after: {} {}", crossings(&before), crossings(&after));
        assert!(rms(&before) > 0.05 && rms(&after) > 0.5 * rms(&before), "{kind:?}: {} then {}", rms(&before), rms(&after));
        assert!(crossings(&slot) > 700.0, "{kind:?}: the slot: {}", crossings(&slot));
        assert!(rms(&low(&slot)) < 0.1 * rms(&low(&before)), "{kind:?}: another track's timeline is silent while the slot plays: {} of {}", rms(&low(&slot)), rms(&low(&before)));
        // Automated: the slot as loud as with no automation, the master's fade and the shaper's
        // lane moving nothing while it plays; after it, the fade is back and the song silent.
        let faded = play(&automated);
        let (alone, heard) = (rms(&slot), rms(&part(&faded, 2.1, 3.9)));
        assert!(alone > 0.05 && (heard / alone - 1.0).abs() < 0.05, "{kind:?}: the slot through the automation as without it: {heard} of {alone}");
        assert!(rms(&part(&faded, 4.3, 5.9)) < 1e-3, "{kind:?}: the timeline after it, faded out: {}", rms(&part(&faded, 4.3, 5.9)));
        assert!(rms(&part(&faded, 0.3, 1.4)) > 0.05, "{kind:?}: and before it, before the fade");
    }
}

/// An input device in a test: on the output's clock, each block of what it hears coming in just
/// after that block played, as a device that hears what sounds the moment it sounds.
struct FakeInput {
    feed: super::input::Feed,
    at: usize,
    _readers: rtrb::Consumer<Box<super::input::Reader>>,
}

impl Rig {
    /// Plugs in an input device of `channels` channels, and a writer for what is recorded.
    fn plug(&mut self, channels: usize) -> (FakeInput, super::recording::Writer) {
        let (feed, reader) = super::input::ring(channels, SR as u32, SR as u32);
        // Room for all a test plays, which goes faster than the writer may keep up with.
        let (samples_tx, samples_rx) = rtrb::RingBuffer::new(channels * SR as usize * 12);
        let (pieces_tx, pieces_rx) = rtrb::RingBuffer::new(1 << 15);
        let (readers_tx, readers_rx) = rtrb::RingBuffer::new(16);
        self.renderer.connect_inputs(samples_tx, pieces_tx, readers_tx);
        assert!(self.commands.push(Command::DeviceInput(Some(Box::new(reader)))).is_ok());
        (FakeInput { feed, at: 0, _readers: readers_rx }, super::recording::Writer::start(samples_rx, pieces_rx))
    }

    /// Plays `seconds` with `signal(frame, channel)` coming in: the left of what comes out.
    fn play_input(&mut self, input: &mut FakeInput, seconds: f32, signal: &dyn Fn(usize, usize) -> f32) -> Vec<f32> {
        let mut buf = vec![0f32; BLOCK * 2];
        let mut out = Vec::new();
        for _ in 0..(seconds * SR / BLOCK as f32).round() as usize {
            self.renderer.process(&mut buf);
            out.extend(buf.chunks_exact(2).map(|f| f[0]));
            let at = input.at;
            input.feed.push(BLOCK, std::time::Duration::ZERO, |f, c| signal(at + f, c));
            input.at += BLOCK;
        }
        out
    }
}

fn input_project() -> (Project, Uid) {
    let mut project = Project::empty();
    project.tempo = 120.0;
    let t = project.add_track("Voice");
    project.track_mut(t).unwrap().input = crate::model::TrackInput::Mono(0);
    (project, t)
}

fn tone(frame: usize) -> f32 {
    (std::f32::consts::TAU * 1000.0 * frame as f32 / SR).sin() * 0.25
}

#[test]
fn monitoring_lets_the_input_through_by_mode_arming_and_transport() {
    use crate::model::Monitor;
    // (mode, armed, playing, recording, heard)
    let cases = [
        (Monitor::Auto, false, false, false, false),
        (Monitor::Auto, true, false, false, true),
        (Monitor::Auto, true, true, false, false),
        (Monitor::Auto, true, true, true, true),
        (Monitor::In, false, true, false, true),
        (Monitor::In, false, false, false, true),
        (Monitor::Off, true, false, false, false),
        (Monitor::Off, true, true, true, false),
    ];
    for (mode, armed, playing, recording, heard) in cases {
        let (mut project, t) = input_project();
        let track = project.track_mut(t).unwrap();
        track.monitor = mode;
        track.arm = armed;
        let mut rig = Rig::new();
        let (mut input, _writer) = rig.plug(1);
        rig.sync(&project, false);
        rig.shared.recording.store(recording, Ordering::Relaxed);
        if playing {
            rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        }
        let out = rig.play_input(&mut input, 0.5, &|f, _| tone(f));
        let level = rms(&out[(0.2 * SR) as usize..]);
        let case = format!("{mode:?} armed={armed} playing={playing} recording={recording}");
        if heard {
            // The tone at its own level through a fader at 0 dB, panned to the middle.
            assert!((level - 0.25 / 2f32.sqrt()).abs() < 0.02, "{case}: {level}");
        } else {
            assert!(level < 1e-6, "{case}: {level}");
        }
    }
}

#[test]
fn a_monitored_input_goes_through_the_tracks_fader_and_meter() {
    let (mut project, t) = input_project();
    let track = project.track_mut(t).unwrap();
    track.monitor = crate::model::Monitor::In;
    track.volume.value = track.volume.normalize(-6.0206);
    let mut rig = Rig::new();
    let (mut input, _writer) = rig.plug(1);
    rig.sync(&project, false);
    let out = rig.play_input(&mut input, 0.5, &|f, _| tone(f));
    let level = rms(&out[(0.2 * SR) as usize..]);
    assert!((level - 0.125 / 2f32.sqrt()).abs() < 0.01, "half as loud at -6 dB: {level}");
    let mut metered = 0f32;
    while let Ok(m) = rig.meters.pop() {
        if m.id == t {
            metered = metered.max(m.peak[0]);
        }
    }
    assert!(metered > 0.05, "the track's meter shows it: {metered}");
}

/// Records `tracks` of `project` from `from` for `seconds` with `signal` coming in, as the app
/// does: the clips laid in, the files closed. Gives the history's label.
#[allow(clippy::too_many_arguments)]
fn record(project: &mut Project, tracks: &[Uid], from: f64, looping: bool, comping: bool, seconds: f32, signal: &dyn Fn(usize, usize) -> f32, late: (u64, u32)) -> (String, crate::media_cache::MediaCache) {
    record_on(Rig::new(), project, tracks, from, looping, comping, seconds, signal, late)
}

/// `record` on a rig that has what the project plays.
#[allow(clippy::too_many_arguments)]
fn record_on(mut rig: Rig, project: &mut Project, tracks: &[Uid], from: f64, looping: bool, comping: bool, seconds: f32, signal: &dyn Fn(usize, usize) -> f32, late: (u64, u32)) -> (String, crate::media_cache::MediaCache) {
    let (mut input, writer) = rig.plug(2);
    let (mut rec, specs) = crate::audio_recorder::AudioRecorder::start(project, tracks, from, looping, comping, writer.progress.clone(), &mut crate::screen::Captures::default()).expect("tracks to record");
    let heard = rec.engine_view(project);
    if late.1 > 0 {
        rig.sync_late(&heard, late.1);
    } else {
        rig.sync(&heard, looping);
    }
    rig.renderer.set_output_delay(late.0);
    let count = specs.len();
    writer.begin(specs, SR as u32);
    while writer.progress.lock().unwrap().takes.len() < count {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    rig.shared.recording.store(true, Ordering::Relaxed);
    rig.commands.push(Command::Seek { beat: from, seq: 1 }).ok();
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
    // A frame at a time from the app's side: the clips grow as it comes in.
    let mut blocks = (seconds * SR / BLOCK as f32).round() as usize;
    while blocks > 0 {
        let n = blocks.min(8);
        rig.play_input(&mut input, (n * BLOCK) as f32 / SR, signal);
        rec.update(project, &mut media, None);
        blocks -= n;
    }
    rig.shared.recording.store(false, Ordering::Relaxed);
    rig.play_input(&mut input, 0.05, signal);
    writer.end();
    rec.stopping = true;
    let begun = std::time::Instant::now();
    while !rec.done() {
        assert!(begun.elapsed().as_secs() < 5, "the files are closed");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    if std::env::var_os("MMS_SHOW_MARKS").is_some() {
        for w in &writer.progress.lock().unwrap().takes {
            eprintln!("{:?} frames={} marks={:?}", w.track, w.frames, w.marks);
        }
    }
    let label = rec.finish(project, &mut media).expect("something recorded");
    (label, media)
}

fn recorded_clip(project: &Project, track: Uid) -> &crate::model::Clip {
    project.track(track).unwrap().clips.iter().find(|c| c.kind() == crate::model::ClipKind::Audio).expect("a recorded clip")
}

fn file_of(clip: &crate::model::Clip) -> (u32, Vec<Vec<f32>>) {
    let crate::model::ClipContent::Audio(m) = &clip.content else { panic!("audio") };
    super::recording::read_wav(m.path.as_deref().unwrap())
}

fn loudest(samples: &[f32]) -> usize {
    samples.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap().0
}

#[test]
fn a_recording_lands_where_it_was_played_along_to_whatever_the_latency() {
    // The output 100 ms behind what is given to it, the mix 20 ms behind that: an impulse played
    // on beat 2 as it was heard comes in that much later, and is put back on beat 2.
    for late in [(0u64, 0u32), (4800, 0), (4800, 960)] {
        let (mut project, t) = input_project();
        project.track_mut(t).unwrap().arm = true;
        let at = SR as usize + late.0 as usize + late.1 as usize;
        let (label, _) = record(&mut project, &[t], 0.0, false, false, 2.0, &|f, _| if f == at { 0.9 } else { 0.0 }, late);
        assert_eq!(label, "Record Audio");
        let clip = recorded_clip(&project, t);
        let (rate, file) = file_of(clip);
        assert_eq!((rate, file.len()), (SR as u32, 1), "one channel at the output's rate");
        let frame = loudest(&file[0]);
        let beat = clip.start - clip.offset + frame as f64 / SR as f64 * 2.0;
        assert!((beat - 2.0).abs() < 0.002, "{late:?}: on beat {beat}");
        assert!(clip.start.abs() < 0.01, "{late:?}: from where it began, {}", clip.start);
    }
}

#[test]
fn several_tracks_record_their_own_channels_at_once() {
    let (mut project, a) = input_project();
    let b = project.add_track("Guitar");
    for (t, input) in [(a, crate::model::TrackInput::Mono(0)), (b, crate::model::TrackInput::Mono(1))] {
        let track = project.track_mut(t).unwrap();
        track.input = input;
        track.arm = true;
    }
    let (first, second) = (SR as usize / 2, SR as usize * 3 / 2);
    let signal = |f: usize, c: usize| if (c == 0 && f == first) || (c == 1 && f == second) { 0.8 } else { 0.0 };
    record(&mut project, &[a, b], 0.0, false, false, 2.0, &signal, (0, 0));
    for (t, beat) in [(a, 1.0), (b, 3.0)] {
        let clip = recorded_clip(&project, t);
        let (_, file) = file_of(clip);
        let frame = loudest(&file[0]);
        let heard = clip.start + frame as f64 / SR as f64 * 2.0;
        assert!((heard - beat).abs() < 0.002, "{} on beat {heard}", project.track(t).unwrap().name);
        assert_eq!(file[0].iter().filter(|x| x.abs() > 0.1).count(), 1, "only its own channel");
    }
}

/// What a pass round the loop holds: a tone that says which pass it was.
fn pass_tone(f: usize, pass_starts: &[usize]) -> f32 {
    let pass = pass_starts.iter().filter(|s| f >= **s).count();
    (std::f32::consts::TAU * 1000.0 * f as f32 / SR).sin() * 0.2 * pass as f32
}

#[test]
fn loop_recording_makes_a_take_of_each_pass_and_comps_the_newest() {
    // Looping beats 0 to 4 (two seconds) from beat 1: the first pass from beat 1, the second the
    // whole loop, the third up to beat 2 where it stops.
    let (mut project, t) = input_project();
    project.track_mut(t).unwrap().arm = true;
    project.loop_range = (0.0, 4.0);
    let starts = [0, (1.5 * SR) as usize, (3.5 * SR) as usize];
    let (label, _) = record(&mut project, &[t], 1.0, true, true, 4.5, &|f, _| pass_tone(f, &starts), (0, 0));
    assert_eq!(label, "Record 3 Takes");
    let clip = recorded_clip(&project, t).clone();
    assert_eq!((clip.start, clip.length), (0.0, 4.0), "over the loop");
    assert!(clip.offset.abs() < 1e-9, "the file starts with the loop: {}", clip.offset);
    let crate::model::ClipContent::Audio(m) = &clip.content else { panic!() };
    assert_eq!(m.takes.len(), 2, "the second and third passes over the first, the clip's own file");
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    let comp: Vec<(f64, f64, u32)> = m.comp.iter().map(|c| (c.start, c.end, c.take)).collect();
    let (second, third) = (m.takes[0].id, m.takes[1].id);
    assert!(comp.len() == 2 && near(comp[0].0, 0.0) && near(comp[0].1, 2.0) && comp[0].2 == third && near(comp[1].0, 2.0) && near(comp[1].1, 4.0) && comp[1].2 == second, "{comp:?}");
    assert!(comp[0].0 == 0.0 && comp[1].1 == 4.0, "the comp meets the clip's edges exactly: {comp:?}");
    // The first pass is padded to start with the loop: silence up to beat 1, then the pass.
    let (_, file) = file_of(&clip);
    let s = |beat: f64| (beat / 2.0 * SR as f64) as usize;
    assert!(rms(&file[0][s(0.1)..s(0.9)]) < 1e-6, "nothing before recording began");
    assert!((rms(&file[0][s(1.2)..s(3.8)]) - 0.2 / 2f32.sqrt()).abs() < 0.01, "the first pass");
    // Each take is the file where its pass is: the clip's file `shift` later.
    for (take, level) in [(second, 0.4), (third, 0.6)] {
        let (_, shift) = m.take_file(take).unwrap();
        let from = ((shift + 0.25) * SR as f64) as usize;
        assert!((rms(&file[0][from..from + (0.5 * SR) as usize]) - level / 2f32.sqrt()).abs() < 0.01, "take {take} at {shift}");
    }
    // Played back, the third pass where it was recorded, the second after it.
    let mut rig = Rig::new();
    let mut media = crate::media_cache::MediaCache::new(Arc::new(|| {}));
    media.insert_audio(m.path.as_deref().unwrap(), crate::audio_data::AudioBuffer::new(SR as u32, file[0].clone(), file[0].clone()));
    rig.media = Some(media);
    project.tracks[0].arm = false;
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let out = capture(&mut rig, 2.0);
    let s = |beat: f64| (beat / 2.0 * SR as f64) as usize;
    let level = |a: f64, b: f64| rms(&out[s(a)..s(b)]) * 2f32.sqrt();
    assert!((level(0.1, 1.9) - 0.6).abs() < 0.02, "the third pass: {}", level(0.1, 1.9));
    assert!((level(2.1, 3.9) - 0.4).abs() < 0.02, "the second pass: {}", level(2.1, 3.9));
}

#[test]
fn a_recording_is_one_step_to_undo() {
    let (mut project, t) = input_project();
    project.track_mut(t).unwrap().arm = true;
    let selection = crate::session::Selection::default();
    let mut history = crate::history::History::start(&project, &selection, "New");
    let before = project.clone();
    let (label, _) = record(&mut project, &[t], 0.0, false, false, 1.0, &|f, _| tone(f), (0, 0));
    history.commit(&mut project, &selection, false, Some(label));
    let recorded = project.clone();
    assert_eq!(recorded.track(t).unwrap().clips.len(), 1);
    let mut selection = selection;
    history.undo(&mut project, &mut selection);
    assert_eq!(project, before);
    history.redo(&mut project, &mut selection);
    assert_eq!(project, recorded);
}

#[test]
fn punching_into_a_clip_with_comping_on_makes_a_take_of_it() {
    use crate::model::ClipContent;
    let (mut project, t) = input_project();
    project.track_mut(t).unwrap().arm = true;
    // A clip from beat 0 to 4 of a file of its own; recording from beat 1 for three beats runs
    // past its end.
    let mut clip = project.new_clip(crate::model::ClipKind::Audio, 0.0, 4.0);
    let ClipContent::Audio(m) = &mut clip.content else { unreachable!() };
    m.path = Some("/virtual/before.wav".into());
    let id = clip.id;
    project.track_mut(t).unwrap().clips.push(clip);
    let (label, _) = record(&mut project, &[t], 1.0, false, true, 1.5, &|f, _| tone(f), (0, 0));
    assert_eq!(label, "Record Audio");
    let clips = &project.track(t).unwrap().clips;
    assert_eq!(clips.len(), 1, "no clip of its own");
    let clip = project.clip(id).unwrap();
    assert!((clip.end() - 4.0).abs() < 0.01, "it ends where recording did: {}", clip.end());
    let ClipContent::Audio(m) = &clip.content else { unreachable!() };
    assert_eq!(m.takes.len(), 1);
    let comp = m.comp[0];
    assert!((comp.start - 1.0).abs() < 0.02 && (comp.end - 4.0).abs() < 0.02 && comp.take == m.takes[0].id, "{comp:?}");
    // The take's file starts where recording did, a beat into the clip: half a second later in
    // its file than the clip's own would be there.
    assert!((m.takes[0].shift + 0.5).abs() < 0.01, "{}", m.takes[0].shift);
    // With comping off, a clip of its own over it instead.
    let (mut project, t) = input_project();
    project.track_mut(t).unwrap().arm = true;
    let mut clip = project.new_clip(crate::model::ClipKind::Audio, 0.0, 4.0);
    let ClipContent::Audio(m) = &mut clip.content else { unreachable!() };
    m.path = Some("/virtual/before.wav".into());
    project.track_mut(t).unwrap().clips.push(clip);
    record(&mut project, &[t], 1.0, false, false, 1.0, &|f, _| tone(f), (0, 0));
    let mut spans: Vec<(f64, f64)> = project.track(t).unwrap().clips.iter().map(|c| (c.start, c.end())).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(spans.len(), 3, "the old clip cut round the new one: {spans:?}");
}

#[test]
fn a_comped_clip_plays_each_take_where_the_comp_picks_it_crossfading_between() {
    use crate::model::{AudioTake, ClipContent};
    let (mut project, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    // The clip (beats 2 to 6) plays a 440 Hz file; a take of 660 Hz, a second later in its own
    // file, is picked from beat 1 to beat 3 of the content.
    let take_path = std::path::PathBuf::from("/virtual/take.wav");
    let n = (SR * 8.0) as usize;
    let other: Vec<f32> = (0..n).map(|i| (std::f32::consts::TAU * 660.0 * i as f32 / SR).sin() * 0.5).collect();
    rig.media.as_mut().unwrap().insert_audio(&take_path, crate::audio_data::AudioBuffer::new(SR as u32, other.clone(), other));
    let clip = &mut project.tracks[0].clips[0];
    let ClipContent::Audio(m) = &mut clip.content else { panic!() };
    m.takes.push(AudioTake { id: 1, path: Some(take_path), media: None, shift: 1.0, pitch: Default::default() });
    m.comp_range(1, 1.0, 3.0);
    rig.sync(&project, false);
    let out = capture(&mut rig, 3.2);
    let s = |beat: f64| (beat / 2.0 * SR as f64) as usize;
    assert!((crossings(&out[s(2.1)..s(2.9)]) - 440.0).abs() < 4.0, "its own file before the take");
    assert!((crossings(&out[s(3.1)..s(4.9)]) - 660.0).abs() < 4.0, "the take where picked: {}", crossings(&out[s(3.1)..s(4.9)]));
    assert!((crossings(&out[s(5.1)..s(5.9)]) - 440.0).abs() < 4.0, "its own file after");
    // Both through their switch at full level, without a click: no jump larger than the tones' own.
    assert!(rms(&out[s(2.9)..s(3.1)]) > 0.25, "crossfaded, not dipped: {}", rms(&out[s(2.9)..s(3.1)]));
    let worst = out[s(2.5)..s(5.5)].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    // Crossfading at equal power, the two together are up to √2 as steep as one alone.
    let steepest = 0.5 * std::f32::consts::TAU * 660.0 / SR * std::f32::consts::SQRT_2;
    assert!(worst < steepest, "a click of {worst} (the tones change by {steepest} at most)");
}

/// What came out of the note effect `device` over `seconds`, each note's end where it really ended.
fn notes_out(rig: &mut Rig, device: Uid, seconds: f32) -> Vec<super::dsp::NoteOn> {
    use super::note_fx::Seen;
    let (tx, mut rx) = rtrb::RingBuffer::new(65536);
    rig.renderer.connect_flows(tx);
    rig.shared.taps[0].store(device.0, Ordering::Relaxed);
    rig.run(seconds);
    let mut out: Vec<super::dsp::NoteOn> = Vec::new();
    while let Ok((_, seen)) = rx.pop() {
        match seen {
            Seen::Out(n) if n.is_off() => out.iter_mut().filter(|o| o.pitch == n.pitch && n.ends(o.end) && o.end > n.beat).for_each(|o| o.end = n.beat),
            Seen::Out(n) => out.push(n),
            _ => {}
        }
    }
    out
}

/// What comes out of `device` with the song played from `beat` up to `to`, at 120 BPM.
fn notes_from(project: &Project, device: Uid, beat: f64, to: f64) -> Vec<super::dsp::NoteOn> {
    let mut rig = Rig::new();
    rig.sync(project, false);
    rig.commands.push(Command::Seek { beat, seq: 1 }).ok();
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    notes_out(&mut rig, device, ((to - beat) / 2.0) as f32)
}

/// A chord of two bars, another after it, through an Arpeggiator set as `values`: the project, its
/// track and the device.
fn arpeggio_project(values: &[(usize, f32)]) -> (Project, Uid, Uid) {
    let (mut project, keys, _) = synth_project();
    let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 16.0);
    if let crate::model::ClipContent::Midi(m) = &mut clip.content {
        for (pitch, start, length) in [(60, 0.0, 8.0), (64, 0.5, 7.5), (67, 1.0, 2.0), (57, 8.0, 3.0), (62, 8.0, 2.0)] {
            m.add(crate::model::Note::new(pitch, start, length, 0.8));
        }
    }
    let id = project.new_id();
    let mut device = Device::create("Arpeggiator", id).unwrap();
    for (i, v) in values {
        device.params[*i].value = device.params[*i].normalize(*v);
    }
    device.pattern.as_mut().unwrap().vary(5);
    device.pattern.as_mut().unwrap().length = 13;
    let track = project.track_mut(keys).unwrap();
    track.clips.push(clip);
    track.devices.insert(0, device);
    (project, keys, id)
}

#[test]
fn an_arpeggio_is_the_same_wherever_the_song_starts() {
    use crate::model::arp;
    for restart in [arp::SONG, arp::KEYS, arp::BAR] {
        for hold in [0.0, 1.0] {
            let (project, _, id) = arpeggio_project(&[(arp::RESTART, restart as f32), (arp::HOLD, hold), (arp::PATTERN, arp::SHUFFLE as f32), (arp::OCTAVES, 2.0), (arp::SWING, 40.0)]);
            let from = |beat: f64| notes_from(&project, id, beat, 15.0);
            let whole = from(0.0);
            assert!(whole.len() > 25, "{}", whole.len());
            for beat in [2.3, 5.0, 9.1, 12.0] {
                let after = |notes: Vec<super::dsp::NoteOn>| notes.into_iter().filter(|n| n.beat > beat + 1e-6 && n.beat < 14.5).map(|n| (n.pitch, (n.beat * 1e4).round() as i64, (n.end * 1e4).round() as i64)).collect::<Vec<_>>();
                assert_eq!(after(from(beat)), after(whole.clone()), "restart {restart}, hold {hold}, from {beat}");
            }
        }
    }
}

#[test]
fn an_arpeggio_of_strummed_chords_is_the_same_wherever_the_song_starts() {
    use crate::model::{arp, strum};
    // In the order the strings are struck, which are more than the keys, each chord on from the last.
    let (mut project, keys, _) = arpeggio_project(&[(arp::RESTART, arp::KEYS as f32), (arp::HOLD, 1.0), (arp::PATTERN, arp::AS_PLAYED as f32)]);
    let id = project.new_id();
    let mut device = Device::create("Strum", id).unwrap();
    for (i, v) in [(strum::TUNING, 1.0), (strum::DIRECTION, 1.0), (strum::TIME, 200.0)] {
        device.params[i].value = device.params[i].normalize(v);
    }
    let track = project.track_mut(keys).unwrap();
    track.devices.insert(0, device);
    if let crate::model::ClipContent::Midi(m) = &mut track.clips[0].content {
        *m = Default::default();
        for (k, chord) in [[60, 64, 67], [57, 60, 64], [62, 65, 69], [55, 59, 62]].into_iter().enumerate() {
            for pitch in chord {
                m.add(crate::model::Note::new(pitch, k as f64 * 4.0, 1.5, 0.8));
            }
        }
    }
    let arpeggiator = track.devices[1].id;
    let from = |beat: f64| notes_from(&project, arpeggiator, beat, 15.0);
    let whole = from(0.0);
    assert!(whole.iter().map(|n| n.pitch).collect::<std::collections::BTreeSet<_>>().len() > 8, "more than the keys");
    for beat in [1.1, 2.3, 6.6, 11.9] {
        assert_eq!(passed(&from(beat), beat + 0.01, 14.0 - beat), passed(&whole, beat + 0.01, 14.0 - beat), "from {beat}");
    }
}

#[test]
fn an_arpeggio_leaves_nothing_sounding() {
    // Keys played through it while the song counts in, let go of before it starts.
    let (mut project, keys, id) = arpeggio_project(&[(crate::model::arp::GATE, 200.0)]);
    project.track_mut(keys).unwrap().clips.clear();
    let mut live = LiveRig::new(&project, Some(keys), false);
    live.rig.run(3.0);
    live.rig.commands.push(Command::Play { count_in: 4.0 }).ok();
    live.note(60, 0.9);
    live.note(64, 0.9);
    assert!(live.rig.run(1.95).0 > 0.05);
    live.note(60, 0.0);
    live.note(64, 0.0);
    live.rig.run(1.5);
    assert!(live.rig.run(0.5).0 < 1e-3, "after the count-in");
    // Held over its end they play on, with the song.
    live.rig.commands.push(Command::Pause).ok();
    live.rig.commands.push(Command::Play { count_in: 4.0 }).ok();
    live.rig.run(0.5);
    live.note(60, 0.9);
    live.rig.run(2.0);
    assert!(live.rig.run(0.5).0 > 0.05, "a key held through it");
    // Switched off as it plays, what it sent ends all the same.
    project.track_mut(keys).unwrap().devices.iter_mut().find(|d| d.id == id).unwrap().enabled = false;
    live.rig.sync(&project, false);
    live.rig.run(1.5);
    assert!(live.rig.run(0.5).0 < 1e-3, "switched off");
}

#[test]
fn chords_led_on_are_the_same_wherever_the_song_starts() {
    use crate::model::{ScaleKind, Scale, Section, chord};
    let (mut project, keys, _) = synth_project();
    let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 16.0);
    if let crate::model::ClipContent::Midi(m) = &mut clip.content {
        // Fifths down and back, one note reaching into the next now and then, and a leap.
        for (k, pitch) in [60, 65, 59, 64, 57, 62, 67, 60, 79, 84, 77, 83, 76, 81, 74, 79].into_iter().enumerate() {
            m.add(crate::model::Note::new(pitch, k as f64, if k % 3 == 0 { 2.5 } else { 0.9 }, 0.8));
        }
    }
    let id = project.new_id();
    let mut device = Device::create("Chord", id).unwrap();
    for (i, v) in [(chord::LEADING, 1.0), (chord::BASS, 1.0)] {
        device.params[i].value = device.params[i].normalize(v);
    }
    let track = project.track_mut(keys).unwrap();
    track.clips.push(clip);
    track.devices.insert(0, device);
    // Another scale halfway: what was before is recalled in its own.
    project.scale = Some(Scale { root: 0, kind: ScaleKind::Major });
    project.sections.push(Section { scale: Some(Scale { root: 7, kind: ScaleKind::Minor }), start: 4.0, ..project.meter_at(0.0) });
    let from = |beat: f64| notes_from(&project, id, beat, 15.9);
    let whole = from(0.0);
    assert!(whole.len() >= 16 * 4, "{}", whole.len());
    for beat in [0.5, 2.2, 3.95, 5.0, 6.3, 9.4, 12.6] {
        let part = from(beat);
        let sounding = |notes: &[super::dsp::NoteOn]| notes.iter().filter(|n| n.beat <= beat + 1e-6 && n.end > beat + 1e-6).map(|n| n.pitch).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(sounding(&part), sounding(&whole), "sounding at {beat}");
        let after = |notes: &[super::dsp::NoteOn]| notes.iter().filter(|n| n.beat > beat + 1e-6 && n.beat < 15.5).map(|n| (n.pitch, (n.beat * 1e4).round() as i64, (n.end * 1e4).round() as i64)).collect::<Vec<_>>();
        assert_eq!(after(&part), after(&whole), "after {beat}");
    }
}

/// What `notes` are from beat `from` on for `beats`, in order: the pitch, and where it starts after
/// `from` and how long it is, in ten-thousandths of a beat.
fn passed(notes: &[super::dsp::NoteOn], from: f64, beats: f64) -> Vec<(i64, u8, i64)> {
    let ticks = |v: f64| (v * 1e4).round() as i64;
    let mut all: Vec<_> = notes.iter().filter(|n| n.beat >= from - 1e-6 && n.beat < from + beats - 1e-6).map(|n| (ticks(n.beat - from), n.pitch, ticks(n.end.min(from + beats) - n.beat))).collect();
    all.sort_unstable();
    all
}

#[test]
fn a_loops_every_pass_is_as_the_first_whatever_is_given_ahead() {
    use crate::model::{chord, humanize, strum};
    // At a tempo no block ends on a beat at. Humanize, after the others, is given their notes ahead.
    for (tempo, names) in [(133.7, &["Arpeggiator"][..]), (133.7, &["Chord"]), (97.3, &["Chord", "Humanize"]), (120.0, &["Quantize", "Chord", "Humanize"]), (111.1, &["Chord", "Humanize", "Arpeggiator"]), (133.7, &["Chord", "Strum", "Arpeggiator"])] {
        let (mut project, keys, _) = synth_project();
        project.tempo = tempo;
        let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 16.0);
        if let crate::model::ClipContent::Midi(m) = &mut clip.content {
            for (k, pitch) in [60, 65, 59, 64, 57, 62, 67, 60, 79, 84, 77, 83, 76, 81, 74, 79].into_iter().enumerate() {
                m.add(crate::model::Note::new(pitch, k as f64, if k % 4 == 3 { 2.5 } else { 0.9 }, 0.8));
            }
        }
        let mut devices = Vec::new();
        for name in names {
            let id = project.new_id();
            let mut device = Device::create(name, id).unwrap();
            let set: &[(usize, f32)] = match *name {
                "Chord" => &[(chord::LEADING, 1.0)],
                "Humanize" => &[(humanize::TIMING, 0.0), (humanize::LEAN, -20.0), (humanize::OCTAVES, 30.0)],
                "Strum" => &[(strum::TUNING, 1.0), (strum::BEAT, 1.0)],
                _ => &[],
            };
            set.iter().for_each(|(i, v)| device.params[*i].value = device.params[*i].normalize(*v));
            devices.push(device);
        }
        let last = devices.last().unwrap().id;
        let track = project.track_mut(keys).unwrap();
        track.clips.push(clip);
        track.devices.splice(0..0, devices);
        project.loop_range = (4.0, 8.0);
        let mut rig = Rig::new();
        rig.sync(&project, true);
        rig.commands.push(Command::Seek { beat: 4.0, seq: 1 }).ok();
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        // A pass's notes start a little before it where they are early.
        let mut passes: Vec<Vec<super::dsp::NoteOn>> = vec![Vec::new()];
        for n in notes_out(&mut rig, last, (3.9 * 4.0 * 60.0 / tempo) as f32) {
            if passes.last().unwrap().last().is_some_and(|l| n.beat < l.beat - 2.0) {
                passes.push(Vec::new());
            }
            passes.last_mut().unwrap().push(n);
        }
        assert_eq!(passes.len(), 4, "{names:?}");
        let heard: Vec<_> = passes.iter().map(|p| passed(p, 4.0, 3.5)).collect();
        assert!(heard[0].len() >= 4, "{names:?}: {:?}", heard[0]);
        for pass in &heard[1..] {
            // The first starts at once what is early in the others.
            assert_eq!(pass.iter().map(|n| n.1).collect::<Vec<_>>(), heard[0].iter().map(|n| n.1).collect::<Vec<_>>(), "{names:?}: {pass:?}\n{:?}", heard[0]);
        }
        assert_eq!(heard[1], heard[2], "{names:?}");
    }
}

#[test]
fn a_note_cut_short_ends_there_on_every_instrument() {
    use super::dsp::{Block, Context, NoteOn, Processor};
    use crate::model::{acid, poly};
    // As they are at first, the Polysynth with its arpeggiator too, the Acid Synth without its pattern.
    let instruments = [("Polysynth", None), ("Polysynth", Some((poly::ARP, 1.0))), ("Acid Synth", Some((acid::SEQUENCER, acid::OFF as f32))), ("FM Synth", None), ("String Synth", None), ("Wind Synth", None), ("Organ", None)];
    for (name, set) in instruments {
        let device = Device::create(name, Uid(1)).unwrap();
        let mut params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        if let Some((i, value)) = set {
            params[i] = value;
        }
        let last = |end: Option<NoteOn>| {
            let Some(Processor::Instrument(mut synth)) = super::dsp::create(name, 48000.0) else { panic!("{name}") };
            let step = 2.0 / 48000.0;
            synth.note_on(NoteOn { beat: 0.0, end: 100.0, ..NoteOn::held(60, 0.8) }, &params);
            let mut loudest = 0.0f32;
            for b in 0..1500u64 {
                if let Some(end) = end.filter(|_| b == 200) {
                    synth.note_on(end, &params);
                }
                let beat = (b * 64) as f64 * step;
                let ctx = Context { sample_rate: 48000.0, beat, position: beat, beats_per_sample: step, len: 64, tempo: 120.0, playing: true, frame: b * 64, scale: 0, swing: Default::default(), oversample: 2, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                if b > 1300 {
                    loudest = block.l.iter().fold(loudest, |top, x| top.max(x.abs()));
                }
            }
            loudest
        };
        let [plays, cut, let_go] = [None, Some(NoteOn::cut(60, 0.0)), Some(NoteOn::off(60))].map(last);
        assert!(plays > 1e-3 && cut < plays * 0.03, "{name}: {cut} cut, {plays} not");
        // The end of a key on its pitch isn't its own.
        assert!(let_go > plays * 0.5, "{name}: {let_go} with a key let go, {plays} without");
    }
}

/// Sets what `from` sends to the return `to`, in dB.
fn send(project: &mut Project, from: Uid, to: Uid, db: f32, pre: bool) {
    let send = project.track_mut(from).unwrap().send_mut(to).expect("there is a send");
    (send.amount.value, send.pre) = (send.amount.normalize(db), pre);
    project.fit_routing();
}

/// A device that only makes what goes through it 1, 5 or 10 `ms` late.
fn late(project: &mut Project, track: Uid, ms: u32) {
    use crate::model::{compressor as c, lookahead};
    let mut device = Device::create("Compressor", project.new_id()).unwrap();
    let choice = lookahead::CHOICES.iter().position(|c| *c == format!("{ms} ms")).expect("a lookahead there is");
    for (param, value) in [(c::LOOKAHEAD, choice as f32), (c::MIX, 0.0), (c::MAKEUP, 0.0)] {
        device.params[param].value = device.params[param].normalize(value);
    }
    project.track_mut(track).unwrap().devices.push(device);
}

/// How loud the body of a tone is as `project` plays it, with room up to where the mix is clipped.
fn heard(project: &Project) -> f32 {
    let (_, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    let mut project = project.clone();
    quiet(&mut project);
    rig.sync(&project, false);
    rms(&capture(&mut rig, 2.5)[(1.2 * SR) as usize..(2.4 * SR) as usize])
}

/// Turns the master 20 dB down.
fn quiet(project: &mut Project) {
    project.master.volume.value = project.master.volume.normalize(-20.0);
}

#[test]
fn a_return_plays_what_is_sent_to_it_as_loud_as_the_send_says() {
    let (mut project, _) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    let tone = project.tracks[0].id;
    let plain = heard(&project);
    let reverb = project.add_return(None);
    let level = |project: &Project| heard(project) / plain;
    let near = |level: f32, expected: f32, why: &str| assert!((level - expected).abs() < 2e-3, "{why}: {level}, not {expected}");
    near(level(&project), 1.0, "nothing is sent yet");
    let half = -6.0206;
    send(&mut project, tone, reverb, half, false);
    near(level(&project), 1.5, "the track, and half of it from the return");
    // The fader takes what is sent after it down too, not what is sent before it.
    let fader = &mut project.track_mut(tone).unwrap().volume;
    fader.value = fader.normalize(half);
    near(level(&project), 0.75, "after the fader");
    send(&mut project, tone, reverb, half, true);
    near(level(&project), 1.0, "before the fader");
    let fader = &mut project.track_mut(tone).unwrap().volume;
    fader.value = 0.0;
    near(level(&project), 0.5, "with the fader down");
    // Muted, a track sends nothing, before its fader or after; soloed, its return is heard with it.
    project.track_mut(tone).unwrap().mute = true;
    near(level(&project), 0.0, "muted");
    let fader = &mut project.track_mut(tone).unwrap().volume;
    fader.value = fader.default;
    let track = project.track_mut(tone).unwrap();
    (track.mute, track.solo) = (false, true);
    near(level(&project), 1.5, "soloed");
    project.track_mut(tone).unwrap().solo = false;
    project.track_mut(reverb).unwrap().solo = true;
    near(level(&project), 0.5, "the return soloed, which what feeds it isn't heard beside");
    let track = project.track_mut(reverb).unwrap();
    (track.mute, track.solo) = (true, false);
    near(level(&project), 1.0, "the return muted");
    // On to another return, from a group, and turned over there.
    project.track_mut(reverb).unwrap().mute = false;
    let second = project.add_return(None);
    send(&mut project, reverb, second, 0.0, false);
    near(level(&project), 2.0, "the first return again from the second");
    project.track_mut(second).unwrap().invert = true;
    near(level(&project), 1.0, "against it");
    let group = project.group_tracks(&[tone]).unwrap();
    send(&mut project, group, second, 0.0, false);
    near(level(&project), 0.0, "and against the group's output too");
}

#[test]
fn what_is_sent_lines_up_with_what_isnt() {
    let (mut project, _) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    let tone = project.tracks[0].id;
    // Each path turned over against the other: silence where they are in step to the sample.
    let first = project.add_return(None);
    let second = project.add_return(None);
    late(&mut project, first, 5);
    project.track_mut(first).unwrap().invert = true;
    send(&mut project, tone, first, 0.0, true);
    assert!(heard(&project) < 1e-5, "a late return: {}", heard(&project));
    // A late track beside it, in a late group.
    let copy = project.duplicate_tracks(&[tone])[0];
    late(&mut project, copy, 10);
    let group = project.group_tracks(&[copy]).unwrap();
    late(&mut project, group, 1);
    assert!(heard(&project) < 1e-5, "with a late track sent there too: {}", heard(&project));
    // On from one late return to the next, which takes the tracks from before their faders too: the
    // tone twice, less it twice from the first, and the second's 2 − 2.
    late(&mut project, second, 10);
    late(&mut project, second, 1);
    send(&mut project, first, second, 0.0, false);
    send(&mut project, tone, second, 0.0, true);
    send(&mut project, group, second, 0.0, false);
    assert!(heard(&project) < 1e-5, "through two of them: {}", heard(&project));
    // They are there: without the second's share of one, that is what is left.
    let plain = 0.05 / 2f32.sqrt();
    send(&mut project, tone, second, -60.0, true);
    assert!((heard(&project) - plain).abs() < 1e-4, "{}", heard(&project));
}

#[test]
fn a_key_from_a_parallel_chain_waits_for_what_it_keys() {
    use crate::model::{AudioSource, Branch};
    let mut project = Project::empty();
    let (drums, pad) = (project.add_track("Drums"), project.add_track("Pad"));
    let machine = project.new_id();
    let mut device = Device::create("Band Split", machine).unwrap();
    device.enabled = true;
    project.track_mut(drums).unwrap().devices.push(device);
    // What comes after the split makes the track late, not what its bands play.
    late(&mut project, drums, 10);
    late(&mut project, pad, 1);
    let mut ducker = Device::create("Ducker", project.new_id()).unwrap();
    ducker.sidechain = Some(AudioSource::Output(Branch { source: machine, output: 0 }));
    project.track_mut(pad).unwrap().devices.push(ducker);
    let snapshot = snapshot::build(&project, false, None, SR, &mut Default::default(), None, None, &mut HashSet::new());
    let keyed = snapshot.tracks[1].devices.last().unwrap();
    assert!(keyed.sidechain.is_some());
    assert_eq!(keyed.key_delay.len(), 48, "1 ms, as late as the pad is there");
    assert_eq!((snapshot.tracks[0].delay.len(), snapshot.tracks[1].delay.len()), (0, 432), "and the pad 9 ms for the drums");
}

/// The largest step from one sample to the next.
fn steepest(signal: &[f32]) -> f32 {
    signal.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

#[test]
fn a_send_goes_up_and_down_without_a_click() {
    for ms in [0, 10] {
        let (mut project, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
        let tone = project.tracks[0].id;
        let back = project.add_return(None);
        // Another track that is late, so what is sent waits in a delay line there.
        if ms > 0 {
            let slow = project.add_track("Slow");
            late(&mut project, slow, ms);
            send(&mut project, slow, back, 0.0, false);
        }
        quiet(&mut project);
        rig.sync(&project, false);
        capture(&mut rig, 1.3);
        let mut out = Vec::new();
        for db in [0.0, -60.0, -12.0, 6.0, -60.0] {
            send(&mut project, tone, back, db, false);
            rig.sync(&project, false);
            out.extend(capture(&mut rig, 0.1));
        }
        // As steep as the tone at the most it gets to, and what going there over 64 samples adds.
        let steep = 0.05 * 3.0 * (std::f32::consts::TAU * 440.0 / SR + 1.0 / 64.0);
        assert!(steepest(&out) < steep, "{ms} ms: {} at most {steep}", steepest(&out));
        // Eleven times round.
        let last = &out[out.len() - 1200..];
        assert!((rms(last) - 0.05 / 2f32.sqrt()).abs() < 1e-4, "{ms} ms: off again, the track alone: {}", rms(last));
    }
}

#[test]
fn sends_sound_the_same_however_the_blocks_fall() {
    let (mut project, _) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    let tone = project.tracks[0].id;
    let back = project.add_return(None);
    late(&mut project, back, 5);
    let id = project.new_id();
    project.track_mut(back).unwrap().insert_device(Device::create("Reverb", id).unwrap());
    send(&mut project, tone, back, -3.0, false);
    let play = |block: usize| {
        let (_, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
        rig.sync(&project, false);
        let mut out = vec![0f32; 2 * 96_000];
        out.chunks_mut(2 * block).for_each(|buf| rig.renderer.process(buf));
        out
    };
    let (whole, parts) = (play(512), play(100));
    assert!(rms(&whole) > 0.1);
    let off = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(off(&whole, &parts) < 1e-3, "{}", off(&whole, &parts));
    // Rendered to a file it is the same, from where the mix begins.
    let (_, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    let snapshot = snapshot::build(&project, false, None, SR, &mut Default::default(), None, rig.media.as_mut(), &mut HashSet::new());
    let latency = snapshot.latency as usize;
    assert_eq!(latency, 240);
    let mut file = vec![0f32; 2 * 90_000];
    super::offline::Offline::new(snapshot, SR, 0.0).render(&mut file);
    assert!(off(&whole[2 * latency..], &file) < 1e-3, "{}", off(&whole[2 * latency..], &file));
}

#[test]
fn a_returns_tail_goes_on_after_what_was_sent_to_it() {
    let (mut project, mut rig) = audio_project(crate::model::StretchMode::Off, None, crate::model::ClipKind::Audio);
    let tone = project.tracks[0].id;
    let back = project.add_return(None);
    let id = project.new_id();
    project.track_mut(back).unwrap().insert_device(Device::create("Reverb", id).unwrap());
    send(&mut project, tone, back, 0.0, true);
    rig.sync(&project, false);
    let out = capture(&mut rig, 3.5);
    let after = &out[(3.05 * SR) as usize..(3.3 * SR) as usize];
    assert!(rms(after) > 1e-3, "the clip ends at 3 s, its reverb doesn't: {}", rms(after));
    // And it is metered as every track is.
    let mut peak = 0f32;
    while let Ok(m) = rig.meters.pop() {
        if m.id == back {
            peak = peak.max(m.peak[0]);
        }
    }
    assert!(peak > 0.05, "{peak}");
}

/// On several threads the tracks play just what they do one after another: what goes into groups,
/// returns, keys and inputs from others is there, and is added up in the same order.
#[test]
fn several_threads_play_what_one_does() {
    use crate::model::Device;
    // Keyed by one that is played after it, so it hears that a slice late, and by one before it.
    let mut project = Project::demo();
    let (first, last) = (project.tracks[1].id, project.tracks[project.tracks.len() - 1].id);
    for (t, source) in [(2, last), (project.tracks.len() - 1, first)] {
        let id = project.new_id();
        let mut ducker = Device::create("Compressor", id).unwrap();
        ducker.sidechain = Some(crate::model::AudioSource::Track(source));
        project.tracks[t].insert_device(ducker);
    }
    let play = |lanes: usize| {
        let mut rig = Rig::new();
        rig.renderer.share(super::crew::Crew::of(lanes, None), true);
        rig.sync(&project, true);
        rig.commands.push(Command::Seek { beat: 150.0, seq: 1 }).ok();
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        capture(&mut rig, 6.0)
    };
    let one = play(1);
    assert!(rms(&one) > 0.01, "there is something to hear");
    for lanes in [2, 4, 8] {
        let several = play(lanes);
        let differs = one.iter().zip(&several).position(|(a, b)| a.to_bits() != b.to_bits());
        assert_eq!(differs, None, "with {lanes} threads");
    }
}

#[test]
fn the_device_chosen_is_the_one_opened_next_time() {
    use super::{BufferSize, Settings, available_hosts};
    let mut config = crate::config::Settings::default();
    assert_eq!(Settings::kept(&config), Settings::default(), "none was chosen yet");
    let chosen = Settings { host: available_hosts().first().copied(), device: Some("Studio".into()), buffer: BufferSize::Fixed(256) };
    chosen.keep_in(&mut config);
    assert_eq!(Settings::kept(&config), chosen);
    // One that this mms doesn't have, as ASIO where it is built without.
    config.audio_host = Some("Nowhere".into());
    assert_eq!(Settings::kept(&config), Settings { host: None, device: None, buffer: BufferSize::Fixed(256) });
    Settings::default().keep_in(&mut config);
    assert_eq!(Settings::kept(&config), Settings::default());
}

/// What the engine has goes back as it is halted: a driver may take a while to let go of the rest.
#[test]
fn a_halted_engine_has_given_back_what_it_played() {
    let mut rig = Rig::new();
    rig.sync(&Project::demo(), false);
    capture(&mut rig, 0.1);
    while rig.garbage.pop().is_ok() {}
    rig.commands.push(Command::Halt).ok();
    capture(&mut rig, 0.1);
    let back = rig.garbage.pop().expect("the snapshot it played");
    assert_eq!(back.tracks.len(), Project::demo().tracks.len());
}

#[test]
#[ignore]
fn where_the_time_goes() {
    let path = std::env::var("MMS_TIME").unwrap();
    let frames: usize = std::env::var("MMS_FRAMES").ok().and_then(|f| f.parse().ok()).unwrap_or(256);
    let seconds: f64 = std::env::var("MMS_SECONDS").ok().and_then(|f| f.parse().ok()).unwrap_or(30.0);
    let project = crate::file::load(path.as_ref()).unwrap().project;
    let mut rig = Rig::new();
    if std::env::var("MMS_OVERSAMPLE").is_err() {
        rig.shared.set_oversample(crate::config::Oversampling::Off);
    }
    rig.media = Some(crate::media_cache::MediaCache::new(Arc::new(|| {})));
    rig.sync(&project, true);
    std::thread::sleep(std::time::Duration::from_secs(4));
    rig.sync(&project, true);
    rig.commands.push(Command::Seek { beat: 0.0, seq: 1 }).ok();
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let mut buf = vec![0f32; frames * 2];
    for _ in 0..(2.0 * SR as f64 / frames as f64) as usize {
        rig.renderer.process(&mut buf);
        while rig.garbage.pop().is_ok() {}
        while rig.meters.pop().is_ok() {}
    }
    super::render::profile::start();
    let blocks = (seconds * SR as f64 / frames as f64) as usize;
    let mut total = 0u64;
    for _ in 0..blocks {
        let at = std::time::Instant::now();
        rig.renderer.process(&mut buf);
        total += at.elapsed().as_nanos() as u64;
        while rig.garbage.pop().is_ok() {}
        while rig.meters.pop().is_ok() {}
    }
    let spent = super::render::profile::take();
    let audio = blocks as f64 * frames as f64 / SR as f64 * 1e9;
    let pct = |ns: u64| ns as f64 / audio * 100.0;
    let get = |id: Uid, kind: u8| spent.get(&(id, kind)).map_or(0, |e| e.0);
    eprintln!("all of process: {:.1}%  render_slice: {:.1}%  master: {:.1}%", pct(total), pct(get(Uid(0), 3)), pct(get(Uid(0), 2)));
    let mut tracks_sum = 0;
    for track in project.tracks.iter() {
        let whole = get(track.id, 1);
        tracks_sum += whole;
        let devices: u64 = track.devices.iter().map(|d| get(d.id, 0)).sum();
        eprintln!("{:>6.2}%  {} (around its devices {:.2}%)", pct(whole), track.name, pct(whole.saturating_sub(devices)));
        for d in &track.devices {
            eprintln!("          {:>6.2}%  {}", pct(get(d.id, 0)), d.name);
        }
    }
    for d in &project.master.devices {
        eprintln!("          {:>6.2}%  master {}", pct(get(d.id, 0)), d.name);
    }
    eprintln!("tracks: {:.1}%", pct(tracks_sum));
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
mod sampler {
    pub fn start(_: i64) {}

    pub fn stop() -> Vec<Vec<u64>> {
        Vec::new()
    }

    pub fn report(_: &[Vec<u64>], _: usize) {}
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[allow(static_mut_refs)]
mod sampler {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicI32, AtomicU64, AtomicUsize, Ordering};

    const DEPTH: usize = 64;
    const MOST: usize = 100_000;
    static mut STACKS: [[u64; DEPTH]; MOST] = [[0; DEPTH]; MOST];
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    static TID: AtomicI32 = AtomicI32::new(0);
    static LO: AtomicU64 = AtomicU64::new(0);
    static HI: AtomicU64 = AtomicU64::new(0);
    static mut TIMER: usize = 0;
    static TEXT_LO: AtomicU64 = AtomicU64::new(0);
    static TEXT_HI: AtomicU64 = AtomicU64::new(0);

    extern "C" fn on_prof(_: libc::c_int, _: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
        unsafe {
            if libc::syscall(libc::SYS_gettid) as i32 != TID.load(Ordering::Relaxed) {
                return;
            }
            let n = COUNT.fetch_add(1, Ordering::Relaxed);
            if n >= MOST {
                return;
            }
            let uc = ctx as *const libc::ucontext_t;
            let regs = &(*uc).uc_mcontext.gregs;
            let (lo, hi) = (LO.load(Ordering::Relaxed), HI.load(Ordering::Relaxed));
            let slot = &mut (*(&raw mut STACKS))[n];
            let rip = regs[libc::REG_RIP as usize] as u64;
            slot[0] = rip;
            let mut rbp = regs[libc::REG_RBP as usize] as u64;
            let mut d = 1;
            let (text_lo, text_hi) = (TEXT_LO.load(Ordering::Relaxed), TEXT_HI.load(Ordering::Relaxed));
            if rip < text_lo || rip >= text_hi {
                let rsp = regs[libc::REG_RSP as usize] as u64;
                for w in 0..128u64 {
                    let at = rsp + w * 8;
                    if at + 8 > hi {
                        break;
                    }
                    let v = *(at as *const u64);
                    if v >= text_lo && v < text_hi {
                        slot[d] = v;
                        d += 1;
                        break;
                    }
                }
            }
            while d < DEPTH && rbp >= lo && rbp + 16 <= hi && rbp % 8 == 0 {
                let ret = *((rbp + 8) as *const u64);
                let next = *(rbp as *const u64);
                slot[d] = ret;
                d += 1;
                if next <= rbp {
                    break;
                }
                rbp = next;
            }
            if d < DEPTH {
                slot[d] = 0;
            }
        }
    }

    pub fn start(every_us: i64) {
        let exe = std::fs::read_link("/proc/self/exe").unwrap();
        for line in std::fs::read_to_string("/proc/self/maps").unwrap().lines() {
            if line.contains("r-xp") && line.ends_with(exe.to_string_lossy().as_ref()) {
                let range = line.split_whitespace().next().unwrap();
                let (lo, hi) = range.split_once('-').unwrap();
                TEXT_LO.store(u64::from_str_radix(lo, 16).unwrap(), Ordering::Relaxed);
                TEXT_HI.store(u64::from_str_radix(hi, 16).unwrap(), Ordering::Relaxed);
            }
        }
        unsafe {
            TID.store(libc::syscall(libc::SYS_gettid) as i32, Ordering::Relaxed);
            let mut attr: libc::pthread_attr_t = std::mem::zeroed();
            libc::pthread_getattr_np(libc::pthread_self(), &mut attr);
            let (mut addr, mut size) = (std::ptr::null_mut(), 0usize);
            libc::pthread_attr_getstack(&attr, &mut addr, &mut size);
            LO.store(addr as u64, Ordering::Relaxed);
            HI.store(addr as u64 + size as u64, Ordering::Relaxed);
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_prof as *const () as usize;
            action.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
            libc::sigaction(libc::SIGPROF, &action, std::ptr::null_mut());
            let mut event: libc::sigevent = std::mem::zeroed();
            event.sigev_notify = libc::SIGEV_THREAD_ID;
            event.sigev_signo = libc::SIGPROF;
            event.sigev_notify_thread_id = TID.load(Ordering::Relaxed);
            let mut timer: libc::timer_t = std::mem::zeroed();
            assert_eq!(libc::timer_create(libc::CLOCK_THREAD_CPUTIME_ID, &mut event, &mut timer), 0);
            TIMER = timer as usize;
            let every = libc::timespec { tv_sec: 0, tv_nsec: every_us * 1000 };
            let spec = libc::itimerspec { it_interval: every, it_value: every };
            assert_eq!(libc::timer_settime(timer, 0, &spec, std::ptr::null_mut()), 0);
        }
    }

    pub fn stop() -> Vec<Vec<u64>> {
        unsafe {
            libc::timer_delete(TIMER as libc::timer_t);
            let n = COUNT.load(Ordering::Relaxed).min(MOST);
            (0..n).map(|i| STACKS[i].iter().take_while(|a| **a != 0).copied().collect()).collect()
        }
    }

    fn names(addrs: &[u64]) -> HashMap<u64, Vec<String>> {
        let exe = std::fs::read_link("/proc/self/exe").unwrap();
        let mut out = HashMap::new();
        let mut ours = Vec::new();
        for &a in addrs {
            let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
            if unsafe { libc::dladdr(a as *const libc::c_void, &mut info) } == 0 || info.dli_fname.is_null() {
                out.insert(a, vec![format!("?{a:x}")]);
                continue;
            }
            let file = unsafe { std::ffi::CStr::from_ptr(info.dli_fname) }.to_string_lossy().into_owned();
            if std::path::Path::new(&file).canonicalize().ok().as_deref() == Some(exe.as_path()) || file == exe.to_string_lossy() {
                ours.push((a, a - info.dli_fbase as u64));
            } else {
                let sym = if info.dli_sname.is_null() { "?".into() } else { unsafe { std::ffi::CStr::from_ptr(info.dli_sname) }.to_string_lossy().into_owned() };
                let lib = std::path::Path::new(&file).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                out.insert(a, vec![format!("{sym} [{lib}]")]);
            }
        }
        let input: String = ours.iter().map(|(_, off)| format!("0x{off:x}\n")).collect();
        let mut child = std::process::Command::new("addr2line")
            .args(["-f", "-i", "-C", "-a", "-e"])
            .arg(&exe)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        {
            use std::io::Write;
            child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        }
        let text = String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned();
        let mut lines = text.lines().peekable();
        let mut k = 0;
        while let Some(line) = lines.next() {
            if !line.starts_with("0x") {
                continue;
            }
            let mut chain = Vec::new();
            while let Some(next) = lines.peek() {
                if next.starts_with("0x") {
                    break;
                }
                let func = lines.next().unwrap().to_string();
                let place = lines.next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
                chain.push(format!("{func} ({place})"));
            }
            if let Some((a, _)) = ours.get(k) {
                out.insert(*a, chain);
            }
            k += 1;
        }
        out
    }

    fn short(name: &str) -> String {
        let mut s = name.to_string();
        for cut in ["mms::audio::", "mms::", "core::", "alloc::"] {
            s = s.replace(cut, "");
        }
        s.chars().take(150).collect()
    }

    pub fn report(stacks: &[Vec<u64>], top: usize) {
        let mut addrs: Vec<u64> = stacks.iter().enumerate().flat_map(|(_, s)| s.iter().enumerate().map(|(i, a)| if i == 0 { *a } else { a - 1 })).collect();
        addrs.sort_unstable();
        addrs.dedup();
        let names = names(&addrs);
        let total = stacks.len() as f64;
        let mut leaf: HashMap<String, usize> = HashMap::new();
        let mut leaf_fn: HashMap<String, usize> = HashMap::new();
        let mut inclusive: HashMap<String, usize> = HashMap::new();
        for s in stacks {
            let mut seen = std::collections::HashSet::new();
            for (i, a) in s.iter().enumerate() {
                let a = if i == 0 { *a } else { a - 1 };
                let chain = names.get(&a).cloned().unwrap_or_default();
                if i == 0 {
                    if let Some(f) = chain.first() {
                        *leaf.entry(short(f)).or_default() += 1;
                    }
                    if let Some(f) = chain.last() {
                        *leaf_fn.entry(short(f)).or_default() += 1;
                    }
                }
                for f in &chain {
                    let f = short(f.split(" (").next().unwrap_or(f));
                    if seen.insert(f.clone()) {
                        *inclusive.entry(f).or_default() += 1;
                    }
                }
            }
        }
        let show = |title: &str, map: HashMap<String, usize>| {
            let mut v: Vec<_> = map.into_iter().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1));
            eprintln!("== {title}");
            for (name, n) in v.into_iter().take(top) {
                eprintln!("{:>6.2}%  {name}", n as f64 / total * 100.0);
            }
        };
        eprintln!("{} samples", stacks.len());
        let mut folded: HashMap<String, usize> = HashMap::new();
        let depth: usize = std::env::var("MMS_FOLD").ok().and_then(|f| f.parse().ok()).unwrap_or(4);
        for s in stacks {
            let mut frames: Vec<String> = Vec::new();
            for (i, a) in s.iter().enumerate().rev() {
                let a = if i == 0 { *a } else { a - 1 };
                for f in names.get(&a).cloned().unwrap_or_default().iter().rev() {
                    frames.push(f.clone());
                }
            }
            let cut = frames.iter().rposition(|f| f.starts_with("mms::audio::render::Effects::process ") || f.starts_with("mms::audio::render::play_devices ") || f.starts_with("mms::audio::render::play_track ") || f.starts_with("mms::audio::tests::bench_effect ")).map_or(0, |p| p + 1);
            let rest: Vec<String> = frames[cut..].iter().map(|f| short(f)).collect();
            let key = rest.iter().take(depth).cloned().collect::<Vec<_>>().join("  >  ");
            *folded.entry(key).or_default() += 1;
        }
        show("folded", folded);
        if std::env::var("MMS_HOT").is_ok() {
            let mut hot: HashMap<u64, usize> = HashMap::new();
            for s in stacks {
                *hot.entry(s[0]).or_default() += 1;
            }
            let mut v: Vec<_> = hot.into_iter().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1));
            let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
            unsafe { libc::dladdr(report as *const () as *const libc::c_void, &mut info) };
            let base = info.dli_fbase as u64;
            eprintln!("== hot instructions (file offsets)");
            for (a, n) in v.into_iter().take(60) {
                let line = names.get(&a).and_then(|c| c.first()).cloned().unwrap_or_default();
                eprintln!("{:>6.2}%  0x{:x}  {}", n as f64 / total * 100.0, a.wrapping_sub(base), short(&line));
            }
        }
        show("innermost (inlined) at the leaf", leaf);
        show("function at the leaf", leaf_fn);
        show("inclusive", inclusive);
    }
}

#[test]
#[ignore]
fn sampled() {
    let path = std::env::var("MMS_TIME").unwrap();
    let frames: usize = std::env::var("MMS_FRAMES").ok().and_then(|f| f.parse().ok()).unwrap_or(256);
    let seconds: f64 = std::env::var("MMS_SECONDS").ok().and_then(|f| f.parse().ok()).unwrap_or(30.0);
    let top: usize = std::env::var("MMS_TOP").ok().and_then(|f| f.parse().ok()).unwrap_or(60);
    let project = crate::file::load(path.as_ref()).unwrap().project;
    let mut rig = Rig::new();
    rig.shared.set_oversample(crate::config::Oversampling::Off);
    rig.media = Some(crate::media_cache::MediaCache::new(Arc::new(|| {})));
    rig.sync(&project, true);
    std::thread::sleep(std::time::Duration::from_secs(4));
    rig.sync(&project, true);
    rig.commands.push(Command::Seek { beat: 0.0, seq: 1 }).ok();
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let mut buf = vec![0f32; frames * 2];
    for _ in 0..(2.0 * SR as f64 / frames as f64) as usize {
        rig.renderer.process(&mut buf);
        while rig.garbage.pop().is_ok() {}
        while rig.meters.pop().is_ok() {}
    }
    sampler::start(250);
    for _ in 0..(seconds * SR as f64 / frames as f64) as usize {
        rig.renderer.process(&mut buf);
        while rig.garbage.pop().is_ok() {}
        while rig.meters.pop().is_ok() {}
    }
    let stacks = sampler::stop();
    sampler::report(&stacks, top);
}

#[test]
#[ignore]
fn bench_effect() {
    let name = std::env::var("MMS_FX").unwrap();
    let seconds: f64 = std::env::var("MMS_SECONDS").ok().and_then(|f| f.parse().ok()).unwrap_or(20.0);
    let mut device = Device::create(&name, Uid(1)).unwrap();
    if let Ok(preset) = std::env::var("MMS_PRESET") {
        let presets = crate::presets::built_in(&name);
        presets.iter().find(|p| p.name == preset).expect("preset").apply(&mut device);
    }
    let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
    let Some(super::dsp::Processor::Effect(mut fx)) = super::dsp::create(&name, SR) else { panic!("an effect") };
    let mut seed = 1u32;
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32 - 0.5
    };
    let blocks = (seconds * SR as f64 / super::dsp::SLICE as f64) as usize;
    let profile = std::env::var("MMS_SAMPLE").is_ok();
    let mut spent = 0u64;
    for b in 0..blocks + 200 {
        if b == 200 && profile {
            sampler::start(250);
        }
        let ctx = super::dsp::Context { sample_rate: SR, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::dsp::SLICE, tempo: 120.0, playing: true, frame: (b * super::dsp::SLICE) as u64, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 };
        let mut block = super::dsp::Block::default();
        for i in 0..super::dsp::SLICE {
            let x = noise() * 0.3;
            (block.l[i], block.r[i]) = (x, noise() * 0.3);
        }
        let at = std::time::Instant::now();
        fx.process_with(&ctx, &params, &mut block, None, &[]);
        if b >= 200 {
            spent += at.elapsed().as_nanos() as u64;
        }
    }
    let audio = blocks as f64 * super::dsp::SLICE as f64 / SR as f64 * 1e9;
    eprintln!("{name}: {:.3}% of one core, {:.1} ns a sample", spent as f64 / audio * 100.0, spent as f64 / (blocks * super::dsp::SLICE) as f64);
    if profile {
        let stacks = sampler::stop();
        sampler::report(&stacks, 50);
    }
}

#[test]
#[ignore]
fn live_like() {
    let path = std::env::var("MMS_TIME").unwrap();
    let frames: usize = std::env::var("MMS_FRAMES").ok().and_then(|f| f.parse().ok()).unwrap_or(256);
    let lanes: usize = std::env::var("MMS_LANES").ok().and_then(|f| f.parse().ok()).unwrap_or(16);
    let project = crate::file::load(path.as_ref()).unwrap().project;
    let mut rig = Rig::new();
    rig.shared.set_oversample(crate::config::Oversampling::Off);
    rig.media = Some(crate::media_cache::MediaCache::new(Arc::new(|| {})));
    rig.renderer.share(super::crew::Crew::of(lanes, Some(48000)), std::env::var("MMS_EAGER").is_ok());
    #[cfg(target_os = "linux")]
    super::crew::lead(48000);
    rig.sync(&project, true);
    std::thread::sleep(std::time::Duration::from_secs(4));
    rig.sync(&project, true);
    rig.commands.push(Command::Seek { beat: 0.0, seq: 1 }).ok();
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let mut buf = vec![0f32; frames * 2];
    let budget = frames as f64 / SR as f64;
    let mut times = Vec::new();
    let period = std::time::Duration::from_secs_f64(budget);
    let mut next = std::time::Instant::now();
    for _ in 0..(30.0 * SR as f64 / frames as f64) as usize {
        let at = std::time::Instant::now();
        rig.renderer.process(&mut buf);
        times.push(at.elapsed().as_secs_f64() / budget);
        while rig.garbage.pop().is_ok() {}
        while rig.meters.pop().is_ok() {}
        next += period;
        if let Some(wait) = next.checked_duration_since(std::time::Instant::now()) {
            std::thread::sleep(wait);
        }
    }
    let times = &times[times.len() / 3..];
    let mean = times.iter().sum::<f64>() / times.len() as f64;
    let mut sorted = times.to_vec();
    sorted.sort_by(f64::total_cmp);
    let q = |p: f64| sorted[((sorted.len() - 1) as f64 * p) as usize];
    eprintln!("load: mean {:.1}%  p99 {:.1}%  max {:.1}%", mean * 100.0, q(0.99) * 100.0, q(1.0) * 100.0);
}
