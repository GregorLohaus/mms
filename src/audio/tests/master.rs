//! What is on the master plays, and tells of itself, as it does on a track.

use super::*;
use crate::audio_data::AudioBuffer;
use crate::model::{Branch, ClipKind, DeviceKind, StretchMode, compressor, delay, eq, split};

type Added = Vec<(Device, Option<Branch>)>;

/// A tone from the first second to the third, with what `add` makes on its track, or on the master.
fn tone(on_master: bool, add: impl Fn(&mut Project, &mut Rig) -> Added) -> (Project, Rig) {
    let (mut project, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
    let added = add(&mut project, &mut rig);
    for track in [&mut project.tracks[0], &mut project.master] {
        track.volume.value = track.volume.normalize(0.0);
    }
    let track = if on_master { &mut project.master } else { &mut project.tracks[0] };
    for (device, branch) in added {
        track.insert_in_chain(device, branch, usize::MAX);
    }
    rig.sync(&project, false);
    (project, rig)
}

fn device(project: &mut Project, name: &str, edits: &[(usize, f32)]) -> Device {
    let mut device = Device::create(name, project.new_id()).unwrap();
    for (i, v) in edits {
        device.params[*i].value = device.params[*i].normalize(*v);
    }
    device
}

/// Only the echo, 400 ms on.
const ECHO: [(usize, f32); 4] = [(delay::SYNC, 0.0), (delay::TIME, 400.0), (delay::FEEDBACK, 0.0), (delay::MIX, 100.0)];

/// What comes out with it on the track and on the master, and how far these are apart, of how loud the first is.
fn both(add: impl Fn(&mut Project, &mut Rig) -> Added) -> (Vec<f32>, Vec<f32>, f32) {
    let [track, master] = [false, true].map(|on_master| capture(&mut tone(on_master, &add).1, 2.5));
    let apart: Vec<f32> = track.iter().zip(&master).map(|(a, b)| a - b).collect();
    let by = rms(&apart) / rms(&track).max(1e-6);
    (track, master, by)
}

fn at(seconds: f32) -> usize {
    (seconds * SR) as usize
}

#[test]
fn every_effect_sounds_on_the_master_as_on_a_track() {
    let differ: Vec<String> = Device::catalog(DeviceKind::AudioFx)
        .iter()
        .filter_map(|name| {
            let (.., by) = both(|project, _| vec![(device(project, name, &[]), None)]);
            (by > 1e-3).then(|| format!("{name} by {by}"))
        })
        .collect();
    assert!(differ.is_empty(), "{differ:?}");
}

#[test]
fn a_split_on_the_master_sends_each_band_through_its_own_chain() {
    let (track, master, by) = both(|project, _| {
        let bands = device(project, "Band Split", &[(split::BANDS, 0.0), (split::crossover(0), 1000.0)]);
        let echo = device(project, "Delay", &ECHO);
        let high = Branch { source: bands.id, output: 1 };
        vec![(bands, None), (echo, Some(high))]
    });
    let begins = |out: &[f32]| rms(&out[at(1.1)..at(1.35)]);
    assert!(begins(&track) > 0.2, "the tone is low, and doesn't wait for the high band's echo: {}", begins(&track));
    assert!(begins(&master) > 0.2, "nor on the master: {}", begins(&master));
    assert!(by < 1e-3, "{by}");
}

#[test]
fn a_reverb_on_the_master_plays_its_impulse_response() {
    let (track, master, by) = both(|project, rig| {
        // An echo of one sample, 300 ms on.
        let path = std::path::PathBuf::from("/virtual/impulse.wav");
        let mut impulse = vec![0.0; at(0.4)];
        impulse[at(0.3)] = 1.0;
        rig.media.as_mut().unwrap().insert_audio(&path, AudioBuffer::new(SR as u32, impulse.clone(), impulse));
        let mut reverb = device(project, "Reverb", &[(crate::model::reverb::MIX, 100.0)]);
        reverb.load_impulse(path);
        vec![(reverb, None)]
    });
    let rings = |out: &[f32]| rms(&out[at(1.6)..at(2.4)]);
    assert!(rings(&track) > 1e-3, "it is heard on a track: {}", rings(&track));
    assert!(rings(&master) > 1e-3, "and on the master: {}", rings(&master));
    assert!(by < 1e-3, "{by}");
}

/// What its editor draws a spectrum of.
#[test]
fn a_watched_device_on_the_master_gives_its_sound() {
    for on_master in [false, true] {
        let (project, mut rig) = tone(on_master, |project, _| vec![(device(project, "EQ", &[(eq::OUTPUT, -12.0)]), None)]);
        let id = if on_master { project.master.devices[0].id } else { project.tracks[0].devices[0].id };
        let (tx, mut taps) = rtrb::RingBuffer::new(1 << 18);
        rig.renderer.connect_taps(tx);
        rig.shared.taps[0].store(id.0, Ordering::Relaxed);
        capture(&mut rig, 2.0);
        let (mut before, mut after) = (Vec::new(), Vec::new());
        while let Ok(super::super::Tapped { device, input: [input, _], output: [output, _], at }) = taps.pop() {
            assert_eq!((device, at.is_some()), (id, true));
            before.push(input);
            after.push(output);
        }
        assert!(before.len() > at(1.5), "on the master: {on_master}: {} samples", before.len());
        let (before, after) = (rms(&before[at(1.2)..]), rms(&after[at(1.2)..]));
        assert!(before > 0.2 && (after / before - 0.25).abs() < 0.01, "on the master: {on_master}: {before} {after}");
    }
}

/// How far it turns down, for its editor.
#[test]
fn a_compressor_on_the_master_tells_what_it_does() {
    for on_master in [false, true] {
        let (_, mut rig) = tone(on_master, |project, _| vec![(device(project, "Compressor", &[(compressor::THRESHOLD, -40.0)]), None)]);
        let (tx, mut probes) = rtrb::RingBuffer::new(8192);
        rig.renderer.connect_probes(tx);
        capture(&mut rig, 2.0);
        let least = std::iter::from_fn(|| probes.pop().ok()).map(|(_, p)| p.gain).fold(1.0, f32::min);
        assert!(least < 0.7, "on the master: {on_master}: {least}");
    }
}
