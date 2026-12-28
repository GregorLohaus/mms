//! What a track takes of another for its input, and what keys a device: that it is to the sample what
//! comes out of where it is taken, wherever that is, and in step with everything else.

use super::*;
use crate::model::{AudioSource, Branch, ClipContent, ClipKind, Monitor, Note, StretchMode, Track, TrackInput, eq, layer, utility};

/// The tone, from beat 2 to 6 on a track of its own, with nothing else.
fn tone_project() -> (Project, Uid) {
    let (project, _) = audio_project(StretchMode::Off, None, ClipKind::Audio);
    let tone = project.tracks[0].id;
    (project, tone)
}

/// Notes on every half beat from beat 2 on, going up from `pitch`.
fn notes(project: &mut Project, track: Uid, pitch: u8) {
    let mut clip = project.new_clip(ClipKind::Midi, 2.0, 4.0);
    let ClipContent::Midi(m) = &mut clip.content else { unreachable!() };
    for k in 0..8 {
        m.add(Note::new(pitch + k, k as f64 / 2.0 + 0.013 * k as f64, 0.3, 0.8));
    }
    project.track_mut(track).unwrap().clips.push(clip);
}

/// Adds a device to the end of the track's chain, or of a parallel one, with some of its parameters
/// set as they are shown.
fn add(project: &mut Project, track: Uid, name: &str, branch: Option<Branch>, params: &[(usize, f32)]) -> Uid {
    let id = project.new_id();
    let mut device = Device::create(name, id).unwrap();
    for (param, value) in params {
        device.params[*param].value = device.params[*param].normalize(*value);
    }
    project.track_mut(track).unwrap().insert_in_chain(device, branch, 99);
    id
}

/// Adds one that only makes what goes through it `ms` late.
fn add_late(project: &mut Project, track: Uid, branch: Option<Branch>, ms: u32) -> Uid {
    late(project, track, ms);
    let device = project.track_mut(track).unwrap().devices.pop().unwrap();
    let id = device.id;
    project.track_mut(track).unwrap().insert_in_chain(device, branch, 99);
    id
}

/// A track that has `source` for its input and always lets it through, upside down.
fn against(project: &mut Project, source: AudioSource) -> Uid {
    let id = project.add_track("Takes");
    let index = project.track_index(id).unwrap();
    project.set_input(index, TrackInput::Source(source)).unwrap();
    let track = &mut project.tracks[index];
    (track.monitor, track.invert) = (Monitor::In, true);
    id
}

/// A copy of a track that keeps only the devices called `keep`, in one chain, and plays by itself.
fn only(project: &mut Project, track: Uid, keep: &[Uid]) -> Uid {
    let places: Vec<usize> = project.track(track).unwrap().devices.iter().enumerate().filter(|(_, d)| keep.contains(&d.id)).map(|(i, _)| i).collect();
    let copy = project.duplicate_tracks(&[track])[0];
    let t = project.track_mut(copy).unwrap();
    let mut devices: Vec<Device> = std::mem::take(&mut t.devices).into_iter().enumerate().filter(|(i, _)| places.contains(i)).map(|(_, d)| d).collect();
    let ids: Vec<Uid> = devices.iter().map(|d| d.id).collect();
    devices.iter_mut().for_each(|d| d.branch = d.branch.filter(|b| ids.contains(&b.source)));
    (t.devices, t.mute) = (devices, false);
    copy
}

/// The most that is left of what `project` plays up to beat 5, from after its faders have opened.
fn left(project: &Project) -> f32 {
    let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
    let mut project = project.clone();
    project.fit_routing();
    quiet(&mut project);
    rig.sync(&project, false);
    rig.run(0.05);
    rig.run(2.45).0
}

/// Checks that a track that has `source` for its input plays what the track `like` does by itself,
/// to the sample and to the bit, or but for `rounding`.
fn same(project: &Project, source: AudioSource, like: Uid, rounding: f32, what: &str) {
    let mut p = project.clone();
    let takes = against(&mut p, source);
    let alone = |p: &Project, muted: Uid| {
        let mut p = p.clone();
        p.track_mut(muted).unwrap().mute = true;
        left(&p)
    };
    assert!(alone(&p, like) > 1e-3 && alone(&p, takes) > 1e-3, "{what}: both are heard: {} {}", alone(&p, like), alone(&p, takes));
    let left = left(&p);
    assert!(left <= rounding, "{what}: {left} is left");
}

#[test]
fn a_track_has_what_comes_out_of_any_effect_of_another_to_the_bit() {
    let (mut p, tone) = tone_project();
    let first = add_late(&mut p, tone, None, 5);
    let drive = add(&mut p, tone, "Distortion", None, &[]);
    let split = add(&mut p, tone, "Band Split", None, &[]);
    let low = Some(Branch { source: split, output: 0 });
    add_late(&mut p, tone, low, 10);
    add(&mut p, tone, "EQ", low, &[(eq::OUTPUT, -3.0)]);
    let layers = add(&mut p, tone, "Audio Layer", None, &[(layer::MIX.level(1), -4.0), (layer::MIX.pan(1), 30.0)]);
    let second = Branch { source: layers, output: 1 };
    let (late_in, drive_in) = (add_late(&mut p, tone, Some(second), 10), add(&mut p, tone, "Distortion", Some(second), &[]));
    let last_in = add_late(&mut p, tone, Some(second), 1);
    add_late(&mut p, tone, None, 1);
    let all: Vec<Uid> = p.track(tone).unwrap().devices.iter().map(|d| d.id).collect();
    p.track_mut(tone).unwrap().mute = true;
    let to_split = &all[..all.iter().position(|d| *d == layers).unwrap()];
    let and = |more: &[Uid]| [to_split, more].concat();
    // Each with the devices that make what comes out of it, in a row where there is a chain.
    let cases: [(&str, AudioSource, Vec<Uid>); 9] = [
        ("the first", AudioSource::Device(first), vec![first]),
        ("one further on", AudioSource::Device(drive), vec![first, drive]),
        ("one with chains", AudioSource::Device(split), to_split.to_vec()),
        ("the first in a chain", AudioSource::Device(late_in), and(&[late_in])),
        ("the next there", AudioSource::Device(drive_in), and(&[late_in, drive_in])),
        ("the last there", AudioSource::Device(last_in), and(&[late_in, drive_in, last_in])),
        ("the device those are on", AudioSource::Device(layers), and(&[layers, late_in, drive_in, last_in])),
        ("the whole track", AudioSource::Track(tone), all.clone()),
        ("after its fader", AudioSource::Fader(tone), all.clone()),
    ];
    for (what, source, keep) in cases {
        let mut p = p.clone();
        let like = only(&mut p, tone, &keep);
        // Muted, a track plays on for what takes it before its fader, not after.
        if let AudioSource::Fader(_) = source {
            let track = p.track_mut(tone).unwrap();
            track.mute = false;
            (track.volume.value, track.pan.value) = (track.volume.normalize(-7.0), track.pan.normalize(-35.0));
            let track = p.track_mut(like).unwrap();
            (track.volume.value, track.pan.value) = (track.volume.normalize(-7.0), track.pan.normalize(-35.0));
            // Heard itself too, it is heard against another like it.
            let other = only(&mut p, tone, &keep);
            p.track_mut(other).unwrap().invert = true;
        }
        same(&p, source, like, 0.0, what);
    }
    // A layer comes out after its level and pan, which are those of the whole with the other layer off.
    let mut p2 = p.clone();
    let like = only(&mut p2, tone, &and(&[layers, late_in, drive_in, last_in]));
    let first_level = &mut p2.track_mut(like).unwrap().devices.iter_mut().find(|d| d.name == "Audio Layer").unwrap().params[layer::MIX.level(0)];
    first_level.value = first_level.normalize(-60.0);
    same(&p2, AudioSource::Output(second), like, 0.0, "a layer");
    // The bands, one of them 10 ms later than the others, make up what the split gives.
    let like = only(&mut p, tone, to_split);
    for output in 0..3 {
        against(&mut p, AudioSource::Output(Branch { source: split, output }));
    }
    assert!(left(&p) < 1e-7, "the bands together: {}", left(&p));
    p.track_mut(like).unwrap().mute = true;
    assert!(left(&p) > 1e-3);
}

#[test]
fn an_instrument_is_heard_alone_wherever_it_is() {
    let (mut p, _) = tone_project();
    let path = p.tracks[0].clips[0].clone();
    let keys = p.add_track("Keys");
    notes(&mut p, keys, 48);
    let clip = p.new_clip(ClipKind::Audio, 2.0, 4.0);
    p.track_mut(keys).unwrap().clips.push(crate::model::Clip { content: path.content, ..clip });
    let (poly, acid) = (add(&mut p, keys, "Polysynth", None, &[]), add(&mut p, keys, "Acid Synth", None, &[]));
    let layers = add(&mut p, keys, "Instrument Layer", None, &[(layer::MIX.level(0), -3.0), (layer::MIX.pan(1), -50.0)]);
    let (one, two) = (Branch { source: layers, output: 0 }, Branch { source: layers, output: 1 });
    let (kick, kick_late) = (add(&mut p, keys, "Kick Synth", Some(one), &[]), add_late(&mut p, keys, Some(one), 5));
    let (deep, deep_eq) = (add(&mut p, keys, "Polysynth", Some(two), &[]), add(&mut p, keys, "EQ", Some(two), &[(eq::OUTPUT, -6.0)]));
    let machine = add(&mut p, keys, "Drum Machine", None, &[]);
    let pad = Branch { source: machine, output: 0 };
    let pad_late = add_late(&mut p, keys, Some(pad), 10);
    add_late(&mut p, keys, None, 1);
    p.tracks[0].mute = true;
    p.track_mut(keys).unwrap().mute = true;
    let cases: [(&str, AudioSource, Vec<Uid>); 8] = [
        ("beside a clip and others", AudioSource::Device(poly), vec![poly]),
        ("after another", AudioSource::Device(acid), vec![acid]),
        ("in a layer", AudioSource::Device(kick), vec![kick]),
        ("with what follows it there", AudioSource::Device(kick_late), vec![kick, kick_late]),
        ("in another layer", AudioSource::Device(deep), vec![deep]),
        ("with its own", AudioSource::Device(deep_eq), vec![deep, deep_eq]),
        ("the layers", AudioSource::Device(layers), vec![layers, kick, kick_late, deep, deep_eq]),
        ("a drum machine", AudioSource::Device(machine), vec![machine, pad_late]),
    ];
    for (what, source, keep) in cases {
        let mut p = p.clone();
        let like = only(&mut p, keys, &keep);
        p.track_mut(like).unwrap().clips.retain(|c| c.kind() == ClipKind::Midi);
        same(&p, source, like, 0.0, what);
    }
    for (what, branch, level) in [("a layer", one, 1), ("another", two, 0)] {
        let mut p = p.clone();
        let like = only(&mut p, keys, &[layers, kick, kick_late, deep, deep_eq]);
        let track = p.track_mut(like).unwrap();
        track.clips.retain(|c| c.kind() == ClipKind::Midi);
        let level = &mut track.devices.iter_mut().find(|d| d.name == "Instrument Layer").unwrap().params[layer::MIX.level(level)];
        level.value = level.normalize(-60.0);
        same(&p, AudioSource::Output(branch), like, 0.0, what);
    }
    // A pad, by the machine with only that one's note played.
    let note = p.track(keys).unwrap().devices.iter().find(|d| d.id == machine).unwrap().kit.as_ref().unwrap().pads[0].note;
    let hits = p.track_mut(keys).unwrap().clips.iter_mut().find(|c| c.kind() == ClipKind::Midi).unwrap();
    let ClipContent::Midi(m) = &mut hits.content else { unreachable!() };
    for (k, n) in m.notes.iter_mut().enumerate() {
        n.pitch = note + 2 * (k % 2) as u8;
    }
    let like = only(&mut p, keys, &[machine, pad_late]);
    let track = p.track_mut(like).unwrap();
    track.clips.retain(|c| c.kind() == ClipKind::Midi);
    let ClipContent::Midi(m) = &mut track.clips[0].content else { unreachable!() };
    m.notes.retain(|n| n.pitch == note);
    same(&p, AudioSource::Output(pad), like, 1e-7, "a pad");
}

#[test]
fn what_a_track_plays_beside_what_it_takes_is_in_step_with_it() {
    let (mut p, tone) = tone_project();
    add_late(&mut p, tone, None, 10);
    let after = |p: &mut Project, track: Uid| {
        add_late(p, track, None, 1);
        add(p, track, "EQ", None, &[(eq::band(0, eq::GAIN), 6.0)]);
    };
    // The tone, another's clip and two synths, each on a track of its own.
    let apart: Vec<Uid> = (0..4).map(|_| p.duplicate_tracks(&[tone])[0]).collect();
    let takes = against(&mut p, AudioSource::Track(tone));
    p.track_mut(tone).unwrap().mute = true;
    // A clip of the same file a beat later.
    let clip = |p: &mut Project| {
        let mut clip = p.track(tone).unwrap().clips[0].clone();
        clip.id = p.new_id();
        clip.start = 3.0;
        clip
    };
    for (k, track) in apart.iter().enumerate().skip(1) {
        p.track_mut(*track).unwrap().devices.clear();
        p.track_mut(*track).unwrap().clips.clear();
        if k == 1 {
            let clip = clip(&mut p);
            p.track_mut(*track).unwrap().clips.push(clip);
        } else {
            notes(&mut p, *track, 50);
            add(&mut p, *track, ["Polysynth", "Drum Machine"][k - 2], None, &[]);
        }
    }
    let own = clip(&mut p);
    p.track_mut(takes).unwrap().clips.push(own);
    notes(&mut p, takes, 50);
    add(&mut p, takes, "Polysynth", None, &[]);
    let machine = add(&mut p, takes, "Drum Machine", None, &[]);
    // Its pads played apart, for one of them to have a chain.
    add(&mut p, takes, "EQ", Some(Branch { source: machine, output: 3 }), &[]);
    for track in apart.iter().chain([&takes]) {
        after(&mut p, *track);
    }
    assert!(left(&p) < 1e-6, "{} is left", left(&p));
    // Without one of them it is there.
    p.track_mut(apart[1]).unwrap().mute = true;
    assert!(left(&p) > 1e-3);
}

#[test]
fn a_track_takes_from_one_that_takes_from_another_and_from_groups_and_returns() {
    let (mut p, tone) = tone_project();
    add_late(&mut p, tone, None, 5);
    // One after the other, each with something of its own on it.
    let one = against(&mut p, AudioSource::Track(tone));
    add_late(&mut p, one, None, 1);
    let drive = add(&mut p, one, "Distortion", None, &[]);
    add(&mut p, one, "EQ", None, &[(eq::OUTPUT, -9.0)]);
    let mut chained = p.clone();
    let like = only(&mut chained, tone, &[p.tracks[0].devices[0].id]);
    let more = chained.track(one).unwrap().devices[..2].to_vec();
    chained.track_mut(like).unwrap().devices.extend(more.into_iter().enumerate().map(|(k, d)| Device { id: Uid(90_000 + k as u64), ..d }));
    for id in [tone, one] {
        chained.track_mut(id).unwrap().mute = true;
    }
    same(&chained, AudioSource::Device(drive), like, 0.0, "a track on from another");
    // A group has what is in it, one of them late, and a return what is sent to it.
    let (mut p, tone) = tone_project();
    let other = p.duplicate_tracks(&[tone])[0];
    add_late(&mut p, other, None, 10);
    add(&mut p, other, "EQ", None, &[(eq::OUTPUT, -9.0)]);
    let group = p.group_tracks(&[tone, other]).unwrap();
    add(&mut p, group, "Distortion", None, &[]);
    let back = p.add_return(None);
    send(&mut p, tone, back, -6.0, false);
    add_late(&mut p, back, None, 5);
    let copy = p.duplicate_tracks(&[group])[0];
    for (track, muted) in [(group, true), (back, true)] {
        p.track_mut(track).unwrap().mute = muted;
    }
    let sent: Vec<Uid> = p.tracks.iter().filter(|t| t.parent == Some(copy)).map(|t| t.id).collect();
    for id in sent {
        send(&mut p, id, back, crate::model::Param::OFF, false);
    }
    same(&p, AudioSource::Track(group), copy, 0.0, "a muted group");
    // The tone at half on a track of its own, 5 ms late: the return alone.
    p.track_mut(copy).unwrap().mute = true;
    p.track_mut(group).unwrap().mute = false;
    let other_group = p.duplicate_tracks(&[group])[0];
    p.track_mut(other_group).unwrap().invert = true;
    let inside: Vec<Uid> = p.tracks.iter().filter(|t| t.parent == Some(other_group)).map(|t| t.id).collect();
    for id in inside {
        send(&mut p, id, back, crate::model::Param::OFF, false);
    }
    let like = p.duplicate_tracks(&[tone])[0];
    p.move_into(like, None);
    send(&mut p, like, back, crate::model::Param::OFF, false);
    let volume = &mut p.track_mut(like).unwrap().volume;
    volume.value = volume.normalize(-6.0);
    same(&p, AudioSource::Track(back), like, 1e-7, "a return");
}

/// How loud the track `takes` is alone, the others as they are.
fn level(project: &Project, takes: Uid) -> f32 {
    let mut p = project.clone();
    p.fit_routing();
    // Everything else against a copy of itself would do too; this one is turned up where the others
    // are out of what is measured, by their own meters.
    let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
    rig.sync(&p, false);
    rig.run(1.2);
    while rig.meters.pop().is_ok() {}
    rig.run(0.5);
    let mut peak = 0f32;
    while let Ok(m) = rig.meters.pop() {
        if m.id == takes {
            peak = peak.max(m.peak[0]);
        }
    }
    peak
}

#[test]
fn mute_and_solo_leave_what_is_taken_before_the_fader_alone() {
    let (mut p, tone) = tone_project();
    let group = p.group_tracks(&[tone]).unwrap();
    let other = p.add_track("Other");
    let before = against(&mut p, AudioSource::Track(tone));
    let after = against(&mut p, AudioSource::Fader(tone));
    let grouped = against(&mut p, AudioSource::Track(group));
    let all = |p: &Project| [before, after, grouped].map(|t| (level(p, t) * 200.0).round() / 200.0);
    let volume = &mut p.track_mut(tone).unwrap().volume;
    volume.value = volume.normalize(-6.0206);
    assert_eq!(all(&p), [0.5, 0.25, 0.25]);
    let set = |p: &Project, id: Uid, set: fn(&mut Track)| {
        let mut p = p.clone();
        set(p.track_mut(id).unwrap());
        p
    };
    assert_eq!(all(&set(&p, tone, |t| t.mute = true)), [0.5, 0.0, 0.0]);
    assert_eq!(all(&set(&p, group, |t| t.mute = true)), [0.5, 0.0, 0.25], "the group's own sound is there before its fader");
    // One of them soloed is heard with what it takes, which isn't heard itself; another soloed, none is.
    for (soloed, level) in [(before, 0.5), (after, 0.25), (grouped, 0.25)] {
        let p = set(&p, soloed, |t| t.solo = true);
        let expected = [before, after, grouped].map(|t| if t == soloed { level } else { 0.0 });
        assert_eq!(all(&p), expected);
        assert_eq!((self::level(&p, group), (heard(&p) / 0.1 - level / 2f32.sqrt()).abs() < 0.002), (0.0, true), "{}", heard(&p) / 0.1);
    }
    for soloed in [other, tone, group] {
        assert_eq!(all(&set(&p, soloed, |t| t.solo = true)), [0.0; 3]);
    }
}

#[test]
fn a_device_that_is_off_gives_what_comes_to_it_and_an_instrument_that_is_off_nothing() {
    let (mut p, tone) = tone_project();
    let slow = add_late(&mut p, tone, None, 5);
    let layers = add(&mut p, tone, "Audio Layer", None, &[(layer::MIX.level(0), -6.0)]);
    let branch = Branch { source: layers, output: 0 };
    let drive = add(&mut p, tone, "Distortion", Some(branch), &[]);
    let keys = p.add_track("Keys");
    p.track_mut(keys).unwrap().mute = true;
    notes(&mut p, keys, 60);
    let poly = add(&mut p, keys, "Polysynth", None, &[]);
    // Its plugin isn't installed here, and something stands in for it on the other track.
    let plugin = |p: &mut Project, track: Uid| {
        let id = add(p, track, "Utility", None, &[]);
        let device = p.track_mut(track).unwrap().devices.iter_mut().find(|d| d.id == id).unwrap();
        device.plugin = Some(crate::model::PluginRef { format: crate::model::PluginFormat::Clap, id: "not.here".into(), path: "/none".into(), state: None });
        id
    };
    let gone = plugin(&mut p, tone);
    let stood_in = plugin(&mut p, tone);
    let half = p.new_id();
    let mut device = Device::create("Utility", half).unwrap();
    device.params[utility::GAIN].value = device.params[utility::GAIN].normalize(-6.0206);
    p.track_mut(tone).unwrap().set_stand_in(stood_in, Some(device));
    p.spare_stand_ins(|_| false);
    let off = |p: &Project, ids: &[Uid]| {
        let mut p = p.clone();
        p.tracks.iter_mut().flat_map(|t| &mut t.devices).filter(|d| ids.contains(&d.id)).for_each(|d| d.enabled = false);
        p
    };
    let take = |p: &Project, source: AudioSource| {
        let mut p = p.clone();
        let t = against(&mut p, source);
        (level(&p, t) * 200.0).round() / 200.0
    };
    let both = off(&p, &[layers, drive]);
    assert_eq!(take(&both, AudioSource::Device(layers)), 0.5, "off, it lets through what comes to it");
    assert_eq!(take(&both, AudioSource::Output(branch)), 0.0, "and its layers play nothing");
    assert_eq!(take(&both, AudioSource::Device(drive)), 0.0);
    let one = off(&p, &[drive]);
    assert_eq!(take(&one, AudioSource::Device(drive)), 0.5, "off in its chain, before the layer's level");
    assert_eq!((take(&both, AudioSource::Device(gone)), take(&both, AudioSource::Device(stood_in))), (0.5, 0.25), "not installed here, and what stands in for it");
    assert!(take(&p, AudioSource::Device(poly)) > 0.05);
    assert_eq!(take(&off(&p, &[poly]), AudioSource::Device(poly)), 0.0);
    // And in step: 5 ms late with the device, on time without.
    for enabled in [true, false] {
        let mut p = off(&p, if enabled { &[] } else { std::slice::from_ref(&slow) });
        let like = only(&mut p, tone, &[slow]);
        p.track_mut(tone).unwrap().mute = true;
        same(&p, AudioSource::Device(slow), like, 0.0, "the late one");
    }
    // A layer off has its chains count for nothing, however late they are.
    let mut p = off(&p, &[layers]);
    add_late(&mut p, tone, Some(branch), 10);
    let snapshot = snapshot::build(&p, false, None, SR, &mut Default::default(), None, None, &mut HashSet::new());
    assert_eq!(snapshot.latency, 240);
}

#[test]
fn an_input_is_heard_by_its_monitoring_and_makes_nothing_late_unheard() {
    let (mut p, tone) = tone_project();
    add_late(&mut p, tone, None, 5);
    let takes = against(&mut p, AudioSource::Track(tone));
    add_late(&mut p, takes, None, 10);
    let latency = |p: &Project| snapshot::build(p, false, None, SR, &mut Default::default(), None, None, &mut HashSet::new()).latency;
    // (mode, armed, recording, heard, how late the mix is)
    for (mode, armed, recording, heard, late) in [
        (Monitor::In, false, false, true, 720),
        (Monitor::Auto, false, false, false, 480),
        (Monitor::Auto, true, false, false, 720),
        (Monitor::Auto, true, true, true, 720),
        (Monitor::Off, true, true, false, 480),
    ] {
        let track = p.track_mut(takes).unwrap();
        (track.monitor, track.arm) = (mode, armed);
        let case = format!("{mode:?} armed={armed} recording={recording}");
        assert_eq!(latency(&p), late, "{case}");
        let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
        rig.shared.recording.store(recording, Ordering::Relaxed);
        rig.sync(&p, false);
        rig.run(1.5);
        let mut peak = 0f32;
        while let Ok(m) = rig.meters.pop() {
            peak = if m.id == takes { peak.max(m.peak[0]) } else { peak };
        }
        assert_eq!(peak > 0.4, heard, "{case}: {peak}");
        assert!(heard || peak == 0.0, "{case}: {peak}");
    }
}

#[test]
fn any_device_keys_another_in_step_with_what_it_keys() {
    use crate::model::duck;
    let (mut p, tone) = tone_project();
    let drums = p.add_track("Drums");
    notes(&mut p, drums, 36);
    let machine = add(&mut p, drums, "Drum Machine", None, &[]);
    let pad = Branch { source: machine, output: 0 };
    let slow = add_late(&mut p, drums, Some(pad), 5);
    let drive = add(&mut p, drums, "Distortion", None, &[]);
    let quiet_end = add(&mut p, drums, "Utility", None, &[(utility::GAIN, -60.0)]);
    p.track_mut(drums).unwrap().mute = true;
    add_late(&mut p, tone, None, 10);
    let ducker = add(&mut p, tone, "Ducker", None, &[]);
    let device = p.tracks[0].devices.last_mut().unwrap();
    device.params[duck::AMOUNT].value = 1.0;
    let played = |p: &Project| {
        let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
        rig.sync(p, false);
        capture(&mut rig, 2.5)
    };
    let keyed = |p: &mut Project, key: AudioSource| {
        p.set_key(ducker, Some(key)).unwrap();
        p.fit_routing();
        played(p)
    };
    let plain = played(&p);
    // As by a track that plays only that.
    let mut p2 = p.clone();
    p2.track_mut(drums).unwrap().devices.retain(|d| d.id != quiet_end);
    let whole = keyed(&mut p2, AudioSource::Track(drums));
    assert!(keyed(&mut p, AudioSource::Device(drive)) == whole && whole != plain, "an effect before the end of the chain");
    assert!(keyed(&mut p, AudioSource::Track(drums)) == plain, "at the end there is nothing to hear");
    // How long each key waits: the tone is 10 ms late at the ducker.
    for (key, wait) in [(AudioSource::Device(slow), 240), (AudioSource::Output(pad), 240), (AudioSource::Device(machine), 240), (AudioSource::Fader(drums), 240 - crate::audio::distortion::LATENCY)] {
        p.set_key(ducker, Some(key)).unwrap();
        let snapshot = snapshot::build(&p, false, None, SR, &mut Default::default(), None, None, &mut HashSet::new());
        let slot = snapshot.tracks[0].devices.last().unwrap();
        assert_eq!((slot.sidechain.is_some(), slot.key_delay.len()), (true, wait), "{key:?}");
    }
}

#[test]
fn a_ring_modding_ducker_meets_its_key_to_the_sample_behind_whatever_is_late() {
    use crate::model::duck;
    let (mut p, tone) = tone_project();
    let drums = p.add_track("Drums");
    notes(&mut p, drums, 36);
    add(&mut p, drums, "Drum Machine", None, &[]);
    // Under where the output is rounded off, and heard After Fader as loud as in the mix.
    let volume = &mut p.track_mut(drums).unwrap().volume;
    volume.value = volume.normalize(-6.0);
    let played = |p: &Project| {
        let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
        rig.sync(p, false);
        capture(&mut rig, 2.5)
    };
    // Late devices before the ducker, on the key's track, and after the ducker.
    for (before, keys, after, ahead) in [(0, 0, 0, 0), (10, 0, 0, 0), (0, 5, 0, 0), (10, 1, 5, 0), (0, 0, 0, 1), (0, 0, 0, 2), (10, 1, 5, 3)] {
        let mut p = p.clone();
        for (track, ms) in [(tone, before), (drums, keys)] {
            if ms > 0 {
                add_late(&mut p, track, None, ms);
            }
        }
        let ducker = add(&mut p, tone, "Ducker", None, &[(duck::MODE, duck::RING as f32), (duck::AMOUNT, 100.0), (duck::LOOKAHEAD, ahead as f32)]);
        if after > 0 {
            add_late(&mut p, tone, None, after);
        }
        p.set_key(ducker, Some(AudioSource::Fader(drums))).unwrap();
        p.fit_routing();
        let both = played(&p);
        let without = |f: &dyn Fn(&mut Project)| {
            let mut p = p.clone();
            f(&mut p);
            played(&p)
        };
        let key = without(&|p| p.track_mut(tone).unwrap().mute = true);
        let sound = without(&|p| p.track_mut(drums).unwrap().mute = true);
        assert!(rms(&key) > 0.01 && rms(&sound) > 0.1);
        // As far as the highest of the key within the lookahead before each moment, all within it after averaged.
        let ahead = crate::model::lookahead::samples(ahead as f32, SR);
        let highest: Vec<f32> = (0..key.len()).map(|i| key[i.saturating_sub(ahead)..=i].iter().fold(0.0, |m, k| k.abs().max(m))).collect();
        let room = |i: usize| highest[i..=i + ahead].iter().sum::<f32>() / (ahead + 1) as f32;
        let off = (0..key.len() - ahead).map(|i| (sound[i] * (1.0 - room(i).min(1.0)) + key[i] - both[i]).abs()).fold(0.0, f32::max);
        assert!(off < 2e-5, "{before}, {keys} and {after} ms late, {ahead} samples ahead: off by {off}");
    }
}

#[test]
fn changing_how_far_ahead_a_ducker_looks_while_it_plays_neither_clicks_nor_drops_out() {
    use crate::model::duck;
    // Two tracks of the same low tone, one through a ducker nothing plays into: what is heard while
    // its Lookahead and its Mode are changed, and the other is held back to meet it.
    let (mut p, tone) = tone_project();
    let clip = p.track_mut(tone).unwrap().clips[0].clone();
    let other = p.add_track("Other");
    let silent = p.add_track("Silent");
    p.track_mut(other).unwrap().clips.push(clip);
    for track in [tone, other] {
        let volume = &mut p.track_mut(track).unwrap().volume;
        volume.value = volume.normalize(-12.0);
    }
    let ducker = add(&mut p, tone, "Ducker", None, &[(duck::AMOUNT, 100.0)]);
    p.set_key(ducker, Some(AudioSource::Fader(silent))).unwrap();
    p.fit_routing();
    let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
    rig.sync(&p, false);
    let steady = capture(&mut rig, 1.5);
    let steady = &steady[steady.len() - 12000..];
    let step = |s: &[f32]| s.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).fold(0.0, f32::max);
    let (loud, bend) = (rms(steady), step(steady));
    for (mode, ahead) in [(1, 3), (1, 1), (1, 0), (1, 2), (0, 2), (1, 2), (1, 3), (0, 0)] {
        let device = p.tracks.iter_mut().flat_map(|t| &mut t.devices).find(|d| d.id == ducker).unwrap();
        for (param, value) in [(duck::MODE, mode), (duck::LOOKAHEAD, ahead)] {
            device.params[param].value = device.params[param].normalize(value as f32);
        }
        rig.sync(&p, false);
        let heard = capture(&mut rig, 0.1);
        assert!(step(&heard) < bend * 1.6, "{mode} {ahead}: it bends by {} where the tone does by {bend}", step(&heard));
        let least = heard.chunks(1024).map(rms).fold(f32::MAX, f32::min);
        assert!(least > loud * 0.6, "{mode} {ahead}: down to {least} from {loud}");
        let after = rms(&heard[2400..]);
        assert!((after / loud - 1.0).abs() < 0.02, "{mode} {ahead}: in step again they are as loud: {after} for {loud}");
    }
}

#[test]
fn a_track_nobody_takes_from_has_nothing_more_to_do() {
    let mut p = Project::demo();
    p.add_return(None);
    p.tracks.iter_mut().flat_map(|t| &mut t.devices).for_each(|d| d.sidechain = None);
    let snapshot = snapshot::build(&p, false, None, SR, &mut Default::default(), None, None, &mut HashSet::new());
    for t in &snapshot.tracks {
        assert!(t.taps.is_empty() && t.takes.is_none() && t.kept.is_none() && t.clips.len() == 0);
        assert!(t.devices.iter().all(|d| !d.apart && d.own.is_empty() && d.beside.len() == 0 && d.outputs.is_empty()));
    }
    // One that is picked costs its own track a tap, and is kept only to be recorded.
    let at = p.tracks.iter().position(Track::takes_clips).unwrap();
    let from = p.tracks.iter().rposition(|t| t.takes_clips() && t.id != p.tracks[at].id).unwrap();
    p.set_input(at, TrackInput::Source(AudioSource::Track(p.tracks[from].id))).unwrap();
    let build = |p: &Project| snapshot::build(p, false, None, SR, &mut Default::default(), None, None, &mut HashSet::new());
    let snapshot = build(&p);
    assert_eq!(snapshot.tracks.iter().map(|t| t.taps.len()).sum::<usize>(), 1);
    assert!(snapshot.tracks[at].takes.is_some() && snapshot.tracks[at].kept.is_none());
    p.tracks[at].arm = true;
    assert!(build(&p).tracks[at].kept.is_some());
}

#[test]
fn what_is_taken_plays_on_without_a_click_while_the_project_is_edited() {
    let (mut p, tone) = tone_project();
    add_late(&mut p, tone, None, 10);
    let takes = against(&mut p, AudioSource::Fader(tone));
    add_late(&mut p, takes, None, 1);
    p.track_mut(takes).unwrap().invert = false;
    let synth = p.add_track("Synth");
    let id = add(&mut p, synth, "Polysynth", None, &[]);
    let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
    quiet(&mut p);
    rig.sync(&p, false);
    capture(&mut rig, 1.3);
    let mut out = Vec::new();
    for step in 0..20 {
        p.track_mut(synth).unwrap().devices.iter_mut().find(|d| d.id == id).unwrap().params[1].value = step as f32 / 20.0;
        rig.sync(&p, false);
        out.extend(capture(&mut rig, 0.05));
    }
    let steep = 0.1 * std::f32::consts::TAU * 440.0 / SR;
    assert!(steepest(&out) < steep * 1.01, "{} at most {steep}", steepest(&out));
    assert!((rms(&out) - 0.1 / 2f32.sqrt()).abs() < 1e-3, "both at full level throughout: {}", rms(&out));
}

/// The tone track 10 ms late before what is taken, another path of 15 ms beside it, and an armed
/// track that takes the tone without letting it through.
fn recording_project() -> (Project, Uid, Uid) {
    let (mut p, tone) = tone_project();
    let slow = add_late(&mut p, tone, None, 10);
    add_late(&mut p, tone, None, 1);
    let slowest = p.add_track("Slowest");
    add_late(&mut p, slowest, None, 10);
    add_late(&mut p, slowest, None, 5);
    let takes = against(&mut p, AudioSource::Device(slow));
    let track = p.track_mut(takes).unwrap();
    (track.monitor, track.arm, track.invert) = (Monitor::Off, true, false);
    p.fit_routing();
    (p, tone, takes)
}

/// `record`, with the tone's file there to play.
fn record_inside(p: &mut Project, takes: Uid, from: f64, looping: bool, seconds: f32, delay: u64) -> (String, crate::media_cache::MediaCache) {
    let (_, rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
    record_on(rig, p, &[takes], from, looping, looping, seconds, &|_, _| 0.0, (delay, 0))
}

#[test]
fn what_a_track_takes_is_recorded_where_it_was_to_the_sample() {
    for (from, delay) in [(0.0, 0u64), (0.0, 4800), (1.0, 4800)] {
        let (mut p, _, takes) = recording_project();
        let (label, mut media) = record_inside(&mut p, takes, from, false, 2.0, delay);
        assert_eq!(label, "Record Audio");
        let clip = recorded_clip(&p, takes).clone();
        assert!((clip.start - from).abs() < 1e-6, "{delay}: from where the song was heard then: {}", clip.start);
        // Ended by ear, too: what was heard till then is there, and no more.
        let heard = 4.0 - (delay as f64 / SR as f64 + 0.015) * 2.0;
        assert!((clip.length - heard).abs() < 0.08, "{delay}: up to where it was heard to: {} beats, not {heard}", clip.length);
        let (rate, file) = file_of(&clip);
        assert_eq!((rate, file.len()), (SR as u32, 2));
        // Played against what it was recorded from: nothing is left while it lasts.
        let ClipContent::Audio(m) = &clip.content else { unreachable!() };
        let path = m.path.clone().unwrap();
        media.insert_audio(&path, crate::audio_data::AudioBuffer::new(rate, file[0].clone(), file[1].clone()));
        let mut like = p.clone();
        let track = like.track_mut(takes).unwrap();
        (track.input, track.arm, track.invert) = (TrackInput::None, false, true);
        let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
        rig.media.as_mut().unwrap().insert_audio(&path, crate::audio_data::AudioBuffer::new(rate, file[0].clone(), file[1].clone()));
        quiet(&mut like);
        rig.sync(&like, false);
        let out = capture(&mut rig, 2.5);
        // Up to a little before it ends, where it fades out.
        let end = ((clip.end() / 2.0 + 0.015) * SR as f64) as usize - 200;
        let start = if from > 0.0 { ((from / 2.0 + 0.015) * SR as f64) as usize + 200 } else { 0 };
        let most = out[start..end].iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(most < 1e-7 && rms(&file[0]) > 0.1, "{from} {delay}: {most} is left");
        assert!(out[end + 600..].iter().any(|x| x.abs() > 0.04), "and after it there is the tone");
    }
}

#[test]
fn round_a_loop_what_is_taken_is_recorded_a_take_each_time() {
    let (mut p, _, takes) = recording_project();
    p.loop_range = (0.0, 4.0);
    let (label, _) = record_inside(&mut p, takes, 0.0, true, 5.0, 2400);
    assert_eq!(label, "Record 3 Takes");
    let clip = recorded_clip(&p, takes).clone();
    assert_eq!((clip.start, clip.length), (0.0, 4.0));
    let ClipContent::Audio(m) = &clip.content else { unreachable!() };
    assert_eq!(m.takes.len(), 2);
    // The tone starts on beat 2 of each pass: the second, whole, to the sample.
    let (_, file) = file_of(&clip);
    let onset = |from: usize| from + file[0][from..].iter().position(|x| x.abs() > 1e-3).unwrap();
    let first = onset(0);
    let (_, shift) = m.take_file(m.takes[0].id).unwrap();
    let second = onset((shift * SR as f64) as usize + 100);
    assert_eq!(second - first, 2 * SR as usize, "a pass later");
}

#[test]
fn a_solo_elsewhere_is_not_recorded() {
    let (mut p, tone, takes) = recording_project();
    let group = p.group_tracks(&[tone]).unwrap();
    let index = p.track_index(takes).unwrap();
    p.set_input(index, TrackInput::Source(AudioSource::Track(group))).unwrap();
    let slowest = p.tracks.iter().find(|t| t.name == "Slowest").unwrap().id;
    p.track_mut(slowest).unwrap().solo = true;
    record_inside(&mut p, takes, 0.0, false, 2.0, 0);
    let (_, file) = file_of(recorded_clip(&p, takes));
    assert!((rms(&file[0][(1.2 * SR) as usize..(1.8 * SR) as usize]) - 0.5 / 2f32.sqrt()).abs() < 1e-3);
}

#[test]
fn it_is_exported_as_it_is_heard() {
    let (mut p, tone) = tone_project();
    let slow = add_late(&mut p, tone, None, 5);
    let split = add(&mut p, tone, "Band Split", None, &[]);
    let branch = Branch { source: split, output: 1 };
    add_late(&mut p, tone, Some(branch), 10);
    for source in [AudioSource::Device(slow), AudioSource::Output(branch), AudioSource::Fader(tone)] {
        let takes = against(&mut p, source);
        add(&mut p, takes, "EQ", None, &[(eq::band(1, eq::GAIN), 9.0)]);
        notes(&mut p, takes, 50);
        add(&mut p, takes, "Drum Machine", None, &[]);
    }
    quiet(&mut p);
    let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
    rig.sync(&p, false);
    let mut live = vec![0f32; BLOCK * 2 * 240];
    live.chunks_mut(BLOCK * 2).for_each(|b| rig.renderer.process(b));
    let snapshot = snapshot::build(&p, false, None, SR, &mut Default::default(), None, rig.media.as_mut(), &mut HashSet::new());
    let latency = snapshot.latency as usize;
    assert!(latency >= 720);
    let mut offline = super::super::offline::Offline::new(snapshot, SR, 0.0);
    let mut out = vec![0f32; live.len() - latency * 2];
    out.chunks_mut(1000).for_each(|b| offline.render(b));
    let most = live[latency * 2..].iter().zip(&out).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
    // The blocks fall elsewhere, which what goes by them (a filter's settings) rounds otherwise.
    assert!(most < 1e-5, "{most} between them");
    assert!(out.iter().any(|x| x.abs() > 0.05));
}

/// What a song's blocks cost as it is, with one track taking another's sound, and armed as well.
#[test]
#[ignore]
fn bench_sources() {
    let project = |change: &dyn Fn(&mut Project, Uid)| {
        let mut p = Project::demo();
        let from = p.tracks.iter().find(|t| t.takes_clips() && !t.clips.is_empty()).unwrap().id;
        change(&mut p, from);
        let mut rig = Rig::new();
        rig.sync(&p, false);
        rig.commands.push(Command::Play { count_in: 0.0 }).ok();
        rig.run(0.5);
        rig
    };
    let takes = |p: &mut Project, from| against(p, AudioSource::Track(from));
    let mut rigs = [
        project(&|_, _| {}),
        project(&|p, _| {
            p.add_track("Empty");
        }),
        project(&|p, from| {
            takes(p, from);
        }),
        project(&|p, from| {
            let id = takes(p, from);
            p.track_mut(id).unwrap().arm = true;
        }),
    ];
    // In turns through the same music, so that whatever else the computer does falls on all.
    let mut buf = vec![0f32; BLOCK * 2];
    let mut took = vec![Vec::new(); rigs.len()];
    for _ in 0..1500 {
        for (rig, took) in rigs.iter_mut().zip(&mut took) {
            let start = std::time::Instant::now();
            rig.renderer.process(&mut buf);
            took.push(start.elapsed().as_secs_f64() * 1e6);
        }
    }
    let median = |mut all: Vec<f64>| {
        all.sort_by(f64::total_cmp);
        all[all.len() / 2]
    };
    let more = |i: usize| median(took[i].iter().zip(&took[0]).map(|(a, b)| a - b).collect());
    println!(
        "a block of {BLOCK}: {:.1} µs, {:.1} more with an empty track, {:.1} with that taking another's sound, {:.1} armed",
        median(took[0].clone()),
        more(1),
        more(2),
        more(3)
    );
}

/// The tone through an Audio Layer: a chain `before` late and a Ducker on its first layer, one `beside`
/// late on its second. Gives the track, the Ducker and the second layer's output.
fn ducked_layers(before: u32, beside: u32, ducker: &[(usize, f32)]) -> (Project, Uid, Uid, Branch) {
    let (mut p, tone) = tone_project();
    let layers = add(&mut p, tone, "Audio Layer", None, &[(layer::MIX.level(0), -6.0), (layer::MIX.level(1), -6.0)]);
    let on = |output| Branch { source: layers, output };
    if before > 0 {
        add_late(&mut p, tone, Some(on(0)), before);
    }
    let ducker = add(&mut p, tone, "Ducker", Some(on(0)), ducker);
    add(&mut p, tone, "EQ", Some(on(1)), &[(eq::OUTPUT, -3.0)]);
    if beside > 0 {
        add_late(&mut p, tone, Some(on(1)), beside);
    }
    (p, tone, ducker, on(1))
}

#[test]
fn a_device_keyed_from_its_own_track_plays_as_keyed_by_another_that_plays_the_same() {
    use crate::model::duck;
    let played = |p: &Project, threads: bool| {
        let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
        let mut p = p.clone();
        p.fit_routing();
        quiet(&mut p);
        if threads {
            rig.renderer.share(crate::audio::crew::Crew::of(3, None), true);
        }
        rig.sync(&p, false);
        capture(&mut rig, 2.5)
    };
    for (before, beside) in [(0, 0), (10, 0), (0, 10), (10, 5), (5, 10)] {
        let (mut p, tone, ducker, second) = ducked_layers(before, beside, &[(duck::AMOUNT, 100.0), (duck::LENGTH, 150.0)]);
        let first = add_late(&mut p, tone, None, 1);
        let track = p.track_mut(tone).unwrap();
        let at = track.devices.iter().position(|d| d.id == first).unwrap();
        track.move_to_chain(at, None, 0);
        // Another track that is the same, silent, whose sound keys it instead.
        let other = p.duplicate_tracks(&[tone])[0];
        p.track_mut(other).unwrap().mute = true;
        let there = |source: AudioSource| {
            let ids: Vec<(Uid, Uid)> = p.track(tone).unwrap().devices.iter().zip(&p.track(other).unwrap().devices).map(|(a, b)| (a.id, b.id)).chain([(tone, other)]).collect();
            source.following(|id| ids.iter().find(|(a, _)| *a == id).unwrap().1)
        };
        let plain = played(&p, false);
        for key in [AudioSource::Output(second), AudioSource::Before(tone), AudioSource::Device(first)] {
            let keyed = |key| {
                let mut p = p.clone();
                p.set_key(ducker, Some(key)).unwrap();
                p
            };
            let own = played(&keyed(key), false);
            assert!(own != plain, "{key:?} keys it");
            assert!(own == played(&keyed(key), true), "{key:?}: the same on several threads");
            // What comes later than what it keys is waited for only on its own track.
            if key != AudioSource::Output(second) || beside <= before {
                assert!(own == played(&keyed(there(key)), false), "{key:?}, {before} and {beside} ms late");
            }
        }
    }
}

#[test]
fn a_ducker_in_a_layer_meets_what_plays_in_another_to_the_sample() {
    use crate::model::duck;
    for (before, beside, ahead) in [(0, 0, 0), (10, 0, 0), (0, 10, 0), (5, 10, 2), (10, 5, 3)] {
        let (mut p, tone, ducker, second) = ducked_layers(before, beside, &[(duck::MODE, duck::RING as f32), (duck::AMOUNT, 100.0), (duck::LOOKAHEAD, ahead as f32)]);
        p.set_key(ducker, Some(AudioSource::Output(second))).unwrap();
        p.fit_routing();
        let snapshot = snapshot::build(&p, false, None, SR, &mut Default::default(), None, None, &mut HashSet::new());
        let own = crate::model::lookahead::samples(ahead as f32, SR) as u32;
        let at = |ms: u32| ms * 48;
        let slot = snapshot.tracks[0].devices.iter().find(|s| s.id == ducker).unwrap();
        assert_eq!((slot.meets.len(), slot.key_delay.len()), (at(beside.saturating_sub(before)) as usize, at(before.saturating_sub(beside)) as usize));
        assert_eq!(snapshot.latency, at(before.max(beside)) + own, "no later than the slowest has it, but for what the ducker takes itself");
        // Each layer by itself: the other's level down, which is after what the first hears of itself.
        let played = |f: &dyn Fn(&mut Project)| {
            let mut p = p.clone();
            f(&mut p);
            let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
            rig.sync(&p, false);
            capture(&mut rig, 2.5)
        };
        let level = |p: &mut Project, k: usize| {
            let param = &mut p.track_mut(tone).unwrap().devices[0].params[layer::MIX.level(k)];
            param.value = param.normalize(crate::model::Param::OFF);
        };
        let both = played(&|_| {});
        let key = played(&|p| level(p, 0));
        let sound = played(&|p| level(p, 1));
        assert!(rms(&key) > 0.05 && rms(&sound) > 0.05);
        let ahead = own as usize;
        let highest: Vec<f32> = (0..key.len()).map(|i| key[i.saturating_sub(ahead)..=i].iter().fold(0.0, |m, k| k.abs().max(m))).collect();
        let room = |i: usize| highest[i..=i + ahead].iter().sum::<f32>() / (ahead + 1) as f32;
        let off = (0..key.len() - ahead).map(|i| (sound[i] * (1.0 - room(i).min(1.0)) + key[i] - both[i]).abs()).fold(0.0, f32::max);
        assert!(off < 2e-5, "{before} and {beside} ms late, {ahead} samples ahead: off by {off}");
    }
}

#[test]
fn a_drum_machines_pad_ducks_another() {
    use crate::model::duck;
    let (mut p, tone) = tone_project();
    p.track_mut(tone).unwrap().clips.clear();
    // Both at once.
    notes(&mut p, tone, 36);
    notes(&mut p, tone, 37);
    let machine = add(&mut p, tone, "Drum Machine", None, &[]);
    let on = |output| Branch { source: machine, output };
    let ducker = add(&mut p, tone, "Ducker", Some(on(1)), &[(duck::AMOUNT, 100.0)]);
    let played = |p: &Project| {
        let (_, mut rig) = audio_project(StretchMode::Off, None, ClipKind::Audio);
        let mut p = p.clone();
        p.fit_routing();
        rig.sync(&p, false);
        capture(&mut rig, 2.5)
    };
    let plain = played(&p);
    p.set_key(ducker, Some(AudioSource::Output(on(0)))).unwrap();
    assert!(played(&p) != plain, "the first pad ducks the second");
    assert!(p.set_key(ducker, Some(AudioSource::Output(on(1)))).is_err() && p.set_key(ducker, Some(AudioSource::Device(machine))).is_err());
}
