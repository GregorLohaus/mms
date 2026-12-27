//! What a Script plays, through the renderer as a track has it.

use super::*;
use crate::model::Uid;

/// Writes `script` into the project's Script.
fn with(script: &str) -> impl Fn(&mut Project) {
    let script = script.to_string();
    move |p: &mut Project| {
        let track = p.tracks.iter_mut().find(|t| t.devices.iter().any(|d| d.name == "Script")).unwrap();
        let id = track.devices.iter().find(|d| d.name == "Script").unwrap().id;
        let made = track.write_script(id, &script).unwrap();
        assert!(made.is_ok(), "{script}: {made:?}");
    }
}

fn run(starts: &[f64], script: &str, round: Option<(f64, f64)>, start: f64, seconds: f64, buffer: usize) -> Vec<Heard> {
    note_run(starts, &[("Script", &[])], with(script), round, start, seconds, buffer)
}

/// Each note heard: where it starts from there on, in 48ths of a beat, its pitch, and its velocity in
/// percent.
fn heard(run: &[Heard]) -> Vec<(i64, u8, i32)> {
    let mut all: Vec<_> = run.iter().filter_map(|h| if let Heard::Note(at, n) = h { (!n.is_off()).then_some((((*at as f64) / 24000.0 * 48.0).round() as i64, n.pitch, (n.velocity * 100.0).round() as i32)) } else { None }).collect();
    all.sort_unstable();
    all
}

fn played(starts: &[f64], script: &str, seconds: f64) -> Vec<(i64, u8, i32)> {
    let one = heard(&run(starts, script, None, 0.0, seconds, 512));
    for buffer in [64, 1000] {
        assert_eq!(heard(&run(starts, script, None, 0.0, seconds, buffer)), one, "in buffers of {buffer}: {script}");
    }
    one
}

const STEPS: &str = "return pattern { step = Length.Eighth, steps = { play(Note.C2), rest, chord { Note.E2, Note.G2 }, play(Note.C3, { velocity = 0.5 }) } }";

#[test]
fn notes_go_through_a_script() {
    let starts = [0.0, 1.0, 2.0, 3.0];
    assert_eq!(played(&starts, "return input", 2.0), [(0, 60, 80), (48, 60, 80), (96, 60, 80), (144, 60, 80)]);
    assert_eq!(played(&starts, "return input:transpose(Interval.Octave):velocity(0.5)", 1.0), [(0, 72, 50), (48, 72, 50)]);
    assert_eq!(played(&starts, "return input:below(Note.C3)", 2.0), []);
    assert_eq!(played(&starts, "return input:from(Note.C3):harmonize { Interval.Fifth }:delay(Length.Eighth)", 1.0), [(24, 60, 80), (24, 67, 80)].into_iter().chain([(72, 60, 80), (72, 67, 80)]).filter(|n| n.0 < 96).collect::<Vec<_>>());
    assert_eq!(played(&starts, "return input:rhythm({ hit, rest, accent }, Length.Quarter)", 2.0), [(0, 60, 80), (96, 60, 100), (144, 60, 80)]);
    assert_eq!(played(&starts, "return input:velocity(ramp { from = 0, to = 1, over = bars(1) }:plus(0.1))", 2.0).iter().map(|n| n.2).collect::<Vec<_>>(), [10, 35, 60, 85]);
    assert_eq!(played(&starts, "return input:where(Each.beat:above(1.5))", 2.0).len(), 2);
    // Two ways at once, one of them later; and what is not heard plays nothing.
    assert_eq!(played(&[0.0], "local unheard = input:transpose(Interval.Fifth) return merge { input, input:delay(beats(1)):transpose(Interval.Octave) }", 1.0), [(0, 60, 80), (48, 72, 80)]);
    // Never softer than a note can be, nor steps shorter than one.
    assert_eq!(played(&[0.0], "return input:velocity(0)", 1.0), [(0, 60, 1)]);
    assert_eq!(heard(&run(&[], "return pattern { step = beats(0.0001), steps = { play(Note.C2) } }", None, 0.0, 0.5, 1000)).len(), 64);
    // Some of them, the same ones each time.
    let some = played(&(0..32).map(|k| k as f64 / 4.0).collect::<Vec<_>>(), "return input:chance(0.5)", 4.0);
    assert!((8..24).contains(&some.len()), "{some:?}");
}

#[test]
fn mms_note_effects_are_parts_of_it() {
    let starts = [0.0, 2.0];
    let arp = played(&starts, "return input:length(Length.Half):harmonize { Interval.MajorThird, Interval.Fifth }:arp { rate = Length.Eighth }", 1.0);
    assert_eq!(arp.iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), [(0, 60), (24, 64), (48, 67), (72, 60)]);
    let echo = played(&[0.0], "return input:echo { every = Length.Quarter, times = 2, fade = 0.5 }", 2.0);
    assert_eq!(echo, [(0, 60, 80), (48, 60, 40), (96, 60, 20)]);
    // What comes a little early is drawn back onto the grid, beside what is left as it is.
    let drawn = played(&[0.95, 2.05], "return merge { input:quantize { grid = Length.Quarter }:transpose(Interval.Octave), input }", 2.0);
    assert_eq!(drawn.iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), [(46, 60), (48, 72), (96, 72), (98, 60)]);
}

#[test]
fn a_generator_plays_by_itself_the_same_wherever_playback_starts() {
    let steps = played(&[], STEPS, 1.5);
    assert_eq!(steps, [(0, 48, 80), (48, 52, 80), (48, 55, 80), (72, 60, 50), (96, 48, 80)]);
    let from = |script: &str, start: f64, seconds: f64| heard(&run(&[], script, None, start, seconds, 512));
    assert_eq!(from(STEPS, 1.0, 0.5), [(0, 52, 80), (0, 55, 80), (24, 60, 50)]);
    // A note that began before sounds on from there.
    let long = "return pattern { step = Length.Whole, steps = { play(Note.C2) } }";
    assert_eq!(from(long, 2.0, 0.5), [(0, 48, 80)]);
    let melody = "return generate { step = Length.Eighth, notes = scale { root = Note.C3, kind = Scale.MinorPentatonic, octaves = 2 }, pick = Pick.Walk { furthest = 2 }, chance = 0.7, velocity = between(0.4, 0.9), seed = 4, repeats = bars(1) }";
    let all = from(melody, 0.0, 6.0);
    let bar = |k: i64| all.iter().filter(|n| n.0.div_euclid(192) == k).map(|n| (n.0 % 192, n.1, n.2)).collect::<Vec<_>>();
    assert!(bar(0).len() >= 3 && bar(0) == bar(1) && bar(1) == bar(2), "{all:?}");
    assert_eq!(from(melody, 4.0, 2.0), bar(1));
    let changing = from(&melody.replace(", repeats = bars(1)", ""), 0.0, 4.0);
    assert!(all.iter().all(|n| [0, 3, 5, 7, 10].contains(&(n.1 % 12)) && (60..=84).contains(&n.1)));
    assert_ne!(changing[..changing.len() / 2].iter().map(|n| n.1).collect::<Vec<_>>(), changing[changing.len() / 2..].iter().map(|n| n.1).collect::<Vec<_>>());
    assert_ne!(from(&melody.replace("seed = 4", "seed = 5"), 0.0, 2.0), bar(0));
}

#[test]
fn a_generator_goes_round_the_songs_loop() {
    // Two beats at 120 bpm are a second: three times round.
    for after in ["", ":humanize { timing = 0, velocity = 0 }", ":quantize { grid = Length.Sixteenth }"] {
        let script = format!("{STEPS}{after}");
        let all = heard(&run(&[], &script, Some((1.0, 3.0)), 1.0, 3.0, 512));
        let once = [(0, 52, 80), (0, 55, 80), (24, 60, 50), (48, 48, 80)];
        let wanted: Vec<_> = (0..3).flat_map(|k| once.map(|(at, pitch, v)| (at + 96 * k, pitch, v))).collect();
        assert_eq!(all, wanted, "{after}");
    }
}

/// A rig whose track plays `script` into an ear.
fn live(script: &str) -> (Rig, Project, Uid, Arc<std::sync::Mutex<Vec<Heard>>>) {
    let mut project = quantize_project(&[], &[("Script", &[])]);
    with(script)(&mut project);
    let keys = project.tracks.iter().find(|t| t.devices.iter().any(|d| d.name == "Script")).unwrap().id;
    let mut rig = Rig::new();
    let mut snapshot = snapshot::build(&project, false, None, SR, &mut rig.known, None, None, &mut rig.regions);
    let heard: Arc<std::sync::Mutex<Vec<Heard>>> = Default::default();
    let slot = snapshot.tracks.iter_mut().flat_map(|t| t.devices.iter_mut()).find(|s| matches!(s.processor, Some(super::super::dsp::Processor::Instrument(_)))).unwrap();
    slot.processor = Some(super::super::dsp::Processor::Plugin(Box::new(Ear { heard: heard.clone(), now: 0 })));
    assert!(rig.commands.push(Command::Snapshot(snapshot)).is_ok());
    (rig, project, keys, heard)
}

#[test]
fn a_generator_that_always_runs_does_with_the_song_stopped() {
    for (runs, count) in [("Always", 4), ("WithSong", 0), ("WhileHeld", 0)] {
        let (mut rig, .., heard) = live(&format!("return pattern {{ step = Length.Eighth, runs = Run.{runs}, steps = {{ play(Note.C2) }} }}"));
        let mut buf = vec![0f32; 512 * 2];
        (0..93).for_each(|_| rig.renderer.process(&mut buf));
        assert_eq!(notes_of(&heard.lock().unwrap()).len(), count, "{runs}");
    }
}

#[test]
fn another_script_ends_what_the_one_before_it_held() {
    let (mut rig, mut project, _, heard) = live("return input:transpose(Interval.Octave)");
    let mut fx = super::super::script::Script::new(crate::script::Language::Notes.make(&project.tracks.iter().flat_map(|t| &t.devices).find_map(|d| d.script.as_ref()).unwrap().plays).as_ref().as_ref().unwrap().notes().unwrap());
    use super::super::note_fx::rig::*;
    let out = super::super::note_fx::rig::run(&mut fx, |_| Vec::new(), &[down(0.0, 60)], 0, 0.5, 64);
    assert_eq!(out.iter().map(|n| (n.pitch, n.is_off())).collect::<Vec<_>>(), [(72, false)]);
    let mut next = super::super::script::Script::new(crate::script::Language::Notes.make(&"return input:transpose(Interval.Fifth)".into()).as_ref().as_ref().unwrap().notes().unwrap());
    use super::super::dsp::NoteEffect;
    next.take_over(&mut fx);
    let out = super::super::note_fx::rig::run(&mut next, |_| Vec::new(), &[down(0.1, 60), up(0.2, 60)], 0, 0.5, 64);
    assert_eq!(out.iter().map(|n| (n.pitch, n.is_off())).collect::<Vec<_>>(), [(72, true), (67, false), (67, true)]);
    // In the renderer the new one is there from the next block on.
    with(STEPS)(&mut project);
    rig.sync(&project, false);
    rig.commands.push(Command::Play { count_in: 0.0 }).ok();
    let mut buf = vec![0f32; 512 * 2];
    (0..40).for_each(|_| rig.renderer.process(&mut buf));
    assert!(!notes_of(&heard.lock().unwrap()).is_empty());
}

#[test]
fn keys_held_run_a_pattern_from_when_they_are_pressed() {
    use super::super::note_fx::rig::*;
    let fx = |script: &str, notes: &[super::super::dsp::NoteOn]| {
        let made = crate::script::Language::Notes.make(&script.into());
        let mut fx = super::super::script::Script::new(made.as_ref().as_ref().unwrap().notes().unwrap());
        super::super::note_fx::rig::run(&mut fx, |_| Vec::new(), notes, 0, 2.0, 64).iter().filter(|n| !n.is_off()).map(|n| ((n.beat * 48.0).round() as i64, n.pitch)).collect::<Vec<_>>()
    };
    let rooted = "return pattern { step = Length.Eighth, runs = Run.WhileHeld, root = Note.C3, steps = { play(Note.C2), play(Note.G2) } }";
    assert_eq!(fx(rooted, &[down(0.25, 62), up(1.5, 62)]), [(12, 50), (36, 57), (60, 50)]);
    // Two keys are two of them; without a root they are one, until the last is let go.
    assert_eq!(fx(rooted, &[down(0.0, 60), down(0.25, 62), up(0.7, 60), up(0.7, 62)]), [(0, 48), (12, 50), (24, 55)]);
    let free = rooted.replace("root = Note.C3, ", "");
    assert_eq!(fx(&free, &[down(0.0, 60), down(0.25, 62), up(0.3, 60), up(1.2, 62)]), [(0, 48), (24, 55), (48, 48)]);
    assert_eq!(fx(&free, &[timed(0.0, 0.9, 60), timed(1.25, 0.5, 60)]), [(0, 48), (24, 55), (60, 48)]);
}

#[test]
fn a_knob_moves_what_a_script_plays() {
    let script = "local up = knob('Hard', { default = 0.25 }) return input:velocity(up)";
    let starts = [0.0, 1.0];
    let turned = |p: &mut Project| {
        with(script)(p);
        let d = p.tracks.iter_mut().flat_map(|t| &mut t.devices).find(|d| d.name == "Script").unwrap();
        d.params[0].value = 0.75;
    };
    assert_eq!(heard(&run(&starts, script, None, 0.0, 1.0, 512)).iter().map(|n| n.2).collect::<Vec<_>>(), [25, 25]);
    assert_eq!(heard(&note_run(&starts, &[("Script", &[])], turned, None, 0.0, 1.0, 512)).iter().map(|n| n.2).collect::<Vec<_>>(), [75, 75]);
}

#[test]
fn what_a_script_plays_is_written_into_a_clip() {
    let mut project = quantize_project(&[0.0], &[("Script", &[])]);
    with(STEPS)(&mut project);
    let device = project.tracks.iter().flat_map(|t| &t.devices).find(|d| d.name == "Script").unwrap().id;
    let clip = crate::bounce::note_clip(&mut project, device, 8.0, 12.0).unwrap();
    let made = project.clip(clip).unwrap();
    let crate::model::ClipContent::Midi(m) = &made.content else { panic!() };
    assert_eq!((made.start, made.length), (8.0, 4.0));
    let mut notes: Vec<_> = m.notes.iter().map(|n| ((n.start * 48.0).round() as i64, n.pitch, (n.length * 48.0).round() as i64)).collect();
    notes.sort_unstable();
    assert_eq!(notes, [(0, 48, 22), (48, 52, 22), (48, 55, 22), (72, 60, 22), (96, 48, 22), (144, 52, 22), (144, 55, 22), (168, 60, 22)]);
    assert!(!project.tracks.iter().flat_map(|t| &t.devices).find(|d| d.id == device).unwrap().enabled);
    assert!(crate::bounce::note_clip(&mut project, Uid(9999), 0.0, 4.0).is_err());
}

#[test]
fn what_is_written_in_c_plays_in_the_songs_key() {
    use crate::model::{Scale, ScaleKind};
    let script = "return pattern { step = Length.Quarter, steps = { play(Note.C2), play(Note.Eb2), play(Note.Fs2), play(Note.Bb2) } }:inSongKey(Scale.Minor)";
    let song = |scale: Option<Scale>| {
        let edit = move |p: &mut Project| {
            with(script)(p);
            p.scale = scale;
        };
        heard(&note_run(&[], &[("Script", &[])], edit, None, 0.0, 1.9, 512)).iter().map(|n| n.1).collect::<Vec<_>>()
    };
    let scale = |root, kind| song(Some(Scale { root, kind }));
    assert_eq!(song(None), [48, 51, 54, 58]);
    // The third and the seventh are the major's; what is between two notes stays between them.
    assert_eq!(scale(0, ScaleKind::Major), [48, 52, 54, 59]);
    // To G and to A it is nearer down, to F up.
    assert_eq!(scale(7, ScaleKind::Minor), [43, 46, 49, 53]);
    assert_eq!(scale(5, ScaleKind::Minor), [53, 56, 59, 63]);
    // A scale of five has no such steps: its nearest notes.
    assert!(scale(9, ScaleKind::MajorPentatonic).iter().all(|k| Scale { root: 9, kind: ScaleKind::MajorPentatonic }.contains(*k)));
}

#[test]
fn every_built_in_script_plays() {
    let presets = crate::presets::built_in("Script");
    assert!(presets.len() >= 10);
    for preset in presets {
        let script = preset.script.as_ref().unwrap();
        let made = crate::script::Language::Notes.make(&script.text);
        assert!(made.is_ok(), "{}: {made:?}", preset.name);
        let load = |p: &mut Project| p.tracks.iter_mut().flat_map(|t| &mut t.devices).filter(|d| d.name == "Script").for_each(|d| assert!(preset.apply(d).is_empty()));
        let starts: Vec<f64> = (0..8).map(f64::from).collect();
        let at = |start: f64| heard(&note_run(&starts, &[("Script", &[])], load, None, start, 4.0, 512));
        let all = at(0.0);
        assert!(all.len() >= 3, "{}: {all:?}", preset.name);
        // What plays by itself is in the song's key, but for drums and the acid's one passing note.
        let drums = ["House Beat", "Dusty Break", "Trap Beat"].contains(&preset.name.as_str());
        if !script.text.contains("input") && !script.text.contains("WhileHeld") && !drums {
            let song = crate::model::Scale { root: 9, kind: crate::model::ScaleKind::Major };
            let edit = |p: &mut Project| {
                load(p);
                p.scale = Some(song);
            };
            let all = heard(&note_run(&[], &[("Script", &[])], edit, None, 0.0, 16.0, 512));
            let outside = all.iter().filter(|n| !song.contains(n.1)).count();
            let passing = if preset.name == "Acid Line" { all.len() / 20 } else { 0 };
            assert!(outside <= passing && !all.is_empty(), "{}: {outside} outside", preset.name);
        }
        // From the second bar on it is what it was there, but for echoes of the first and what each keyboard's notes were before.
        if !script.text.contains("input") && !script.text.contains("Always") && !script.text.contains(":delay") && !script.text.contains("WhileHeld") {
            let (whole, later) = (all.iter().filter(|n| n.0 >= 192).map(|n| (n.0 - 192, n.1, n.2)).filter(|n| n.0 < 192).collect::<Vec<_>>(), at(4.0));
            assert_eq!(later.iter().filter(|n| n.0 < 192 && n.0 > 0).collect::<Vec<_>>(), whole.iter().filter(|n| n.0 > 0).collect::<Vec<_>>(), "{}", preset.name);
        }
    }
}

/// Two tracks of the same notes, one through an Audio Script that takes its time and one through none
/// but turned over: nothing is left, live as in a render, as the mixer knows how late the script is.
#[test]
fn an_audio_script_is_in_step_with_the_other_tracks() {
    let mix = |script: Option<&str>| {
        let (mut project, keys, other) = synth_project();
        for track in [keys, other] {
            let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 8.0);
            if let crate::model::ClipContent::Midi(m) = &mut clip.content {
                m.add(crate::model::Note::new(60, 0.5, 1.0, 0.3));
            }
            let id = project.new_id();
            let t = project.track_mut(track).unwrap();
            t.clips.push(clip);
            t.devices.push(Device::create("Audio Script", id).unwrap());
            let own = script.filter(|_| track == keys).unwrap_or("return input:invert()");
            assert!(t.write_script(id, own).unwrap().is_ok());
        }
        let snapshot = snapshot::build(&project, false, None, SR, &mut Default::default(), None, None, &mut HashSet::new());
        let latency = snapshot.latency;
        let mut out = vec![0f32; SR as usize * 2];
        super::super::offline::Offline::new(snapshot, SR, 0.0).render(&mut out);
        (latency, out.iter().map(|x| (*x as f64).powi(2)).sum::<f64>())
    };
    let (none, whole) = mix(None);
    for script in ["return input:limit { gain = 0 }", "return mix { input:limit { gain = 0 }:limit { gain = 0 }, input:limit {}:level(0) }"] {
        let (latency, left) = mix(Some(script));
        assert!(latency > none && left < whole * 1e-4, "{script}: {latency} late, {:.1} dB left", 10.0 * (left / whole).log10());
    }
}
