//! Arranging: the song, its tracks and clips, and their automation.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::json;

use super::{App, BEAT, CLIP, CLIPS as CLIP_IDS, Did, END, ANY_TRACK, LENGTH, NO_SEND, ON, PARAM, PATH, Run, START, TARGET, TARGET_DEVICE, TARGET_RETURN, TRACK, TRACKS as TRACK_IDS, changes, done, edit_point, new_point, remove_point, something};
use crate::bounce::Bounce;
use crate::mcp::tool::{Args, Kind, Param, Tool};
use crate::model::{AutomationLane, AutomationShape, Clip, ClipContent, ClipKind, Correction, MediaRef, Melody, Monitor, PictureMode, PitchEdits, PitchNote, ScaleKind, Section, StretchMode, TrackInput, Uid, View, melody};
use crate::session::{Snap, TimeSelection};
use crate::ui::{arranger, media};

const BPM: Param = Param::new("bpm", Kind::Number { least: 20.0, most: 400.0, unit: "beats per minute" }, "The tempo").needed();
const AT: Param = Param { needed: false, about: "Where in the song: the section there; without it, at the playhead", ..BEAT };
const BEATS_PER_BAR: Param = Param::new("beats_per_bar", Kind::count(1, 16), "The time signature: so many quarter notes to a bar").needed();
const SWING: Param = Param::new("percent", Kind::Number { least: 0.0, most: 100.0, unit: "percent" }, "How late every second note comes").needed();
const SWING_OF: Param = Param::new("of", Kind::Choice(|| vec!["1/4", "1/8", "1/16", "1/32"]), "Which notes swing");
const ROOT: Param = Param::new("root", Kind::Choice(|| crate::model::NOTE_NAMES.to_vec()), "The note the scale starts from; without it there is no scale");
const SCALE: Param = Param::new("scale", Kind::Choice(|| ScaleKind::ALL.into_iter().map(|s| s.key()).collect()), "Which scale, with root");
const TO: Param = Param::new("to", Kind::from_zero("beats"), "Where it goes").needed();

pub static SONG: Tool<Run> = Tool {
    name: "song",
    title: "The song",
    about: "Sets what goes for the whole song or a section of it: tempo, time signature, swing and scale.",
    open: false,
    actions: &[
        changes("tempo", "sets the tempo", &[BPM], |app, _, args| {
            app.project.tempo = args.need("bpm")?;
            done()
        }),
        changes("time_signature", "sets a section's time signature", &[BEATS_PER_BAR, AT], |app, _, args| {
            set_section(app, args, |section| {
                section.beats_per_bar = args.need("beats_per_bar")?;
                Ok(())
            })
        }),
        changes("swing", "sets how a section swings", &[SWING, SWING_OF, AT], |app, _, args| {
            set_section(app, args, |section| {
                section.swing = args.need::<f64>("percent")? / 100.0;
                if let Some(of) = args.get::<String>("of") {
                    section.swing_unit = crate::model::division::parse(&of, &crate::ui::sections::swing_units()).ok_or("no such note value")?;
                }
                Ok(())
            })
        }),
        changes("scale", "sets a section's scale, or none", &[ROOT, SCALE, AT], |app, _, args| set_section(app, args, |section| {
            section.scale = match (args.get::<String>("root"), args.get::<String>("scale")) {
                (Some(root), Some(scale)) => crate::model::Scale::parse(&format!("{root} {scale}")),
                (None, None) => None,
                _ => return Err("a scale needs both its root and which it is".into()),
            };
            Ok(())
        })),
        changes("add_section", "starts a section there; gives where, on the start of a bar", &[BEAT], |app, _, args| {
            let start = app.project.add_section(args.need("beat")?).ok_or("a section already starts there")?;
            app.step("Add Section");
            Ok(json!({ "start": start }).into())
        }),
        changes("remove_section", "joins the section that starts there to the one before", &[START], |app, _, args| {
            let start = args.need("start")?;
            if !app.project.sections.iter().any(|s| s.start == start) {
                return Err("no section starts there (get_song sections lists them)".into());
            }
            app.project.remove_section(start);
            app.did("Remove Section")
        }),
        changes("move_section", "has the section that starts there start elsewhere", &[START, TO], |app, _, args| {
            let from = args.need("start")?;
            if app.project.move_section(from, args.need("to")?) == from {
                return Err("it can't move there".into());
            }
            app.did("Move Section")
        }),
    ],
};

/// Changes the section where an action says.
fn set_section(app: &mut App, args: &Args, set: impl FnOnce(&mut Section) -> Result<(), String>) -> Did {
    let at = args.get("beat").unwrap_or(app.session.transport.playhead);
    let mut section = app.project.meter_at(at);
    set(&mut section)?;
    app.project.set_meter_at(at, section);
    app.did("Edit Section")
}

const ABOVE: Param = Param::new("above", Kind::Id, "The track it goes above, in the same group");
const UNDER: Param = Param::new("below", Kind::Id, "The track it goes below, in the same group");
const TRACK_NAME: Param = Param::new("name", Kind::Text, "What the track is called");
const GROUP: Param = Param::new("group", Kind::Id, "The group it goes into, by its id; without it, out of its group");
const VOLUME: Param = Param::new("volume", Kind::Number { least: -60.0, most: 6.0, unit: "dB" }, "How loud it is: -60 is silence");
const PAN: Param = Param::new("pan", Kind::within(-100.0, 100.0), "From left (-100) to right (100)");
const INPUT: Param = Param::new("input", Kind::Text, "What it records and lets through: none, a channel from 1, two as 1+2, system (all the computer plays) or program:<name> (one program; get_library audio_inputs), or a track or device by its key (get_library audio_sources)");
const MONITOR: Param = Param::new("monitor", Kind::Choice(|| Monitor::ALL.into_iter().map(|m| m.key()).collect()), "When its input is heard: auto is while armed, unless the song plays without recording");
/// What a track has set, the master only the first two.
const SET_TRACK: &[Param] = &[
    ANY_TRACK,
    VOLUME,
    PAN,
    TRACK_NAME,
    Param::new("mute", Kind::Flag, "Nothing of it is heard"),
    Param::new("solo", Kind::Flag, "Only it and other soloed ones are heard"),
    Param::new("inverted", Kind::Flag, "The phase of what comes out of it is turned"),
    Param::new("armed", Kind::Flag, "Its input is recorded when the song is"),
    INPUT,
    MONITOR,
    Param::new("collapsed", Kind::Flag, "A group's tracks are hidden in the arrangement"),
    Param::new("own_process", Kind::Flag, "Its plugins run in a process of their own, so that one that crashes takes nothing with it"),
];
const RETURN: Param = Param::new("return", Kind::Id, "A return's id").needed();
const SENT: Param = Param::new("amount", Kind::Number { least: -60.0, most: 6.0, unit: "dB" }, "How much of it goes there: -60 is off");
const TAKEN: Param = Param::new("taken", Kind::Choice(|| vec!["pre", "post"]), "Before the track's fader (pre) or after it (post)");

pub static TRACKS: Tool<Run> = Tool {
    name: "tracks",
    title: "Tracks",
    about: "Makes, groups and sets up tracks, and what they send to returns, tracks whose effects many share. get_state tells how they are.",
    open: false,
    actions: &[
        changes("add", "adds an empty track, after the others or beside one, and selects it; gives its id", &[TRACK_NAME, ABOVE, UNDER], |app, _, args| {
            let name = args.get("name").unwrap_or_else(|| app.project.next_track_name());
            let beside = [(ABOVE, false), (UNDER, true)].into_iter().find(|(p, _)| args.raw(p.name).is_some());
            let id = match beside {
                Some((param, below)) => {
                    let beside = app.project.tracks[app.track_at(args, param.name)?].id;
                    let id = app.project.add_track_beside(beside, below).ok_or("a track goes beside a track, not a return")?;
                    app.project.track_mut(id).ok_or("no such track")?.name = name;
                    id
                }
                None => app.project.add_track(name),
            };
            app.session.selection.track = Some(id);
            Ok(json!({ "track": id.0 }).into())
        }),
        changes("add_return", "adds a return, and selects it; gives its id", &[TRACK_NAME], |app, _, args| {
            let id = app.project.add_return(args.get("name"));
            app.session.selection.track = Some(id);
            app.step("Add Return");
            Ok(json!({ "track": id.0 }).into())
        }),
        changes("set", "changes what is given of a track; the master track has only a volume and a pan", SET_TRACK, set_track),
        changes("remove", "removes a track, a group with the tracks in it, or a return with all that is sent to it", &[TRACK], |app, _, args| on_group(app, args, arranger::GroupAction::Delete)),
        changes("send", "sets how much of a track goes to a return, and from where; gives what it is then", &[TRACK, RETURN, SENT, TAKEN], send),
        changes("duplicate", "copies tracks with all that is on them; gives the copies' ids", &[TRACK_IDS], |app, _, args| {
            let tracks = app.tracks_at(args)?;
            Ok(json!({ "tracks": app.duplicate_tracks(&tracks) }).into())
        }),
        changes("select", "selects a track: the device panel shows its devices, and MIDI goes to it", &[TRACK], |app, _, args| {
            let track = app.track_at(args, "track")?;
            app.session.selection.track = Some(app.project.tracks[track].id);
            done()
        }),
        changes("group", "puts tracks in a new group; gives its id", &[TRACK_IDS], |app, _, args| {
            let tracks = app.tracks_at(args)?;
            let group = app.project.group_tracks(&tracks).ok_or("nothing to group")?;
            app.step("Group Tracks");
            Ok(json!({ "group": group.0 }).into())
        }),
        changes("ungroup", "takes a group away, its tracks staying", &[TRACK], |app, _, args| {
            app.group_at(args)?;
            on_group(app, args, arranger::GroupAction::Ungroup)
        }),
        changes("move_to_group", "moves a track into a group or out of it", &[TRACK, GROUP], |app, _, args| {
            let track = app.project.tracks[app.track_at(args, "track")?].id;
            let group = args.get("group").map(|id| app.track_index(id)).transpose()?.map(|i| app.project.tracks[i].id);
            if !app.project.move_into(track, group) {
                return Err("it can't move there".into());
            }
            app.did("Move to Group")
        }),
    ],
};

/// What the menu of a track does with it.
fn on_group(app: &mut App, args: &Args, action: fn(Uid) -> arranger::GroupAction) -> Did {
    let track = app.project.tracks[app.track_at(args, "track")?].id;
    arranger::apply_group_action(&mut app.project, &mut app.session, action(track));
    done()
}

fn set_track(app: &mut App, _: &eframe::egui::Context, args: &Args) -> Did {
    something(args, &SET_TRACK[1..])?;
    let track = app.any_track(args)?;
    let (id, takes_clips) = (track.id, track.takes_clips());
    if id == app.project.master.id && SET_TRACK[3..].iter().any(|p| args.raw(p.name).is_some()) {
        return Err("the master track has only a volume and a pan".into());
    }
    if args.raw("armed").is_some() && !takes_clips {
        return Err(track.no_clips().into());
    }
    if args.raw("collapsed").is_some() && !track.group {
        return Err("only a group is collapsed".into());
    }
    if let Some(key) = args.get::<String>("input") {
        let input = match TrackInput::from_key(&key) {
            Some(TrackInput::Source(_)) => TrackInput::Source(app.source(&key)?),
            input => input.ok_or("`input` is none, a channel from 1, two side by side (1+2), system or a key of get_library audio_sources")?,
        };
        app.project.set_input(app.track_index(id)?, input)?;
    }
    let track = app.any_track_mut(args)?;
    for (param, name) in [(&mut track.volume, "volume"), (&mut track.pan, "pan")] {
        if let Some(value) = args.get(name) {
            param.value = param.normalize(value);
        }
    }
    let flags = [
        (&mut track.mute, "mute"),
        (&mut track.solo, "solo"),
        (&mut track.invert, "inverted"),
        (&mut track.arm, "armed"),
        (&mut track.collapsed, "collapsed"),
        (&mut track.own_process, "own_process"),
    ];
    for (flag, name) in flags {
        *flag = args.get(name).unwrap_or(*flag);
    }
    if let Some(name) = args.get("name") {
        track.name = name;
    }
    if let Some(monitor) = args.get::<String>("monitor").and_then(|key| Monitor::from_key(&key)) {
        track.monitor = monitor;
    }
    done()
}

fn send(app: &mut App, _: &eframe::egui::Context, args: &Args) -> Did {
    let (track, to) = (app.track_at(args, "track")?, app.return_at(args, "return")?);
    let send = app.project.tracks[track].send_mut(to).ok_or(NO_SEND)?;
    if let Some(amount) = args.get("amount") {
        send.amount.value = send.amount.normalize(amount);
    }
    send.pre = args.get::<String>("taken").map_or(send.pre, |taken| taken == "pre");
    let is = format!("{} {}", send.amount.format(send.amount.value), if send.pre { "pre" } else { "post" });
    // What this one closes the way for goes at once, not with the next frame.
    app.project.fit_routing();
    Ok(json!({ "send": is }).into())
}

const CLIP_NAME: Param = Param::new("name", Kind::Text, "Its name, and that of those linked to it");
const CLIP_START: Param = Param { needed: false, ..START };
const CLIP_LENGTH: Param = Param::new("length", Kind::Number { least: 0.03125, most: f64::INFINITY, unit: "beats" }, "How long it is, by trimming");
const MUTED: Param = Param::new("muted", Kind::Flag, "It is there but not heard or seen");
const FILE_TRACK: Param = Param::new("track", Kind::Id, "A track's id; else a new track, or the one it is on");
const FADE_IN: Param = Param::new("fade_in", Kind::from_zero("beats"), "How long it fades in at its start, over a loop's passes");
const FADE_OUT: Param = Param::new("fade_out", Kind::from_zero("beats"), "How long it fades out at its end");
/// What a clip has set.
const SET_CLIP: &[Param] = &[CLIP, CLIP_NAME, CLIP_START, CLIP_LENGTH, MUTED, CLIP_GAIN, FADE_IN, FADE_OUT, FILE_TRACK];
const KIND: Param = Param::new("kind", Kind::Choice(|| vec!["midi", "audio", "video", "animation"]), "What it holds").needed();
const ENTRY: Param = Param::new("entry", Kind::Id, "A clip in the clip bank, by its id there (get_song bank)").needed();
const ENTRIES: Param = Param::new("entries", Kind::List(&Kind::Id), "Clips in the clip bank, by their ids there").needed();
const LOOP: Param = Param::new("range", Kind::Numbers(&["start", "end"]), "What of its content plays round and round, in beats of it, as given");
const TAKE: Param = Param::new("take", Kind::count(0, u32::MAX as i64), "Which take (get_clips takes): 0 is what is drawn, or the clip's own file").needed();
const IN_START: Param = Param::new("start", Kind::any("beats of the content"), "From where").needed();
const IN_END: Param = Param::new("end", Kind::any("beats of the content"), "To where").needed();

pub static CLIPS: Tool<Run> = Tool {
    name: "clips",
    title: "Clips",
    about: "Makes and changes clips. get_clips tells of them; the notes tool writes notes.",
    open: false,
    actions: &[
        changes("add", "adds an empty clip to a track; gives its id", &[TRACK, KIND, START, LENGTH], |app, _, args| {
            let track = app.track_at(args, "track")?;
            let kind = match args.need::<String>("kind")?.as_str() {
                "midi" => ClipKind::Midi,
                "audio" => ClipKind::Audio,
                "video" => ClipKind::Video,
                _ => ClipKind::Animation,
            };
            if !app.project.tracks[track].takes_clips() {
                return Err(app.project.tracks[track].no_clips().into());
            }
            let clip = app.project.new_clip(kind, args.need("start")?, args.need("length")?);
            let id = clip.id;
            app.project.tracks[track].clips.push(clip);
            made(app, id)
        }),
        changes("set", "changes what is given of a clip: renames, moves, trims or mutes it, sets how loud it is and how it fades", SET_CLIP, set_clip),
        changes("remove", "deletes clips", &[CLIP_IDS], |app, _, args| {
            let clips = app.clips_at(args)?;
            app.project.remove_clips(&clips);
            app.session.selection.prune(&app.project);
            done()
        }),
        changes("import", "adds a media or MIDI file as a clip; gives its id", &[PATH, BEAT, FILE_TRACK], |app, _, args| {
            let track = args.get("track").map(|id| app.track_index(id)).transpose()?;
            let path: PathBuf = args.need("path")?;
            let id = media::import_file(&mut app.project, &mut app.video, track, args.need("beat")?, &path)?;
            media::queue_auto_stretch(&app.project, &mut app.session, id);
            app.step("Import File");
            Ok(json!({ "clip": id.0 }).into())
        }),
        changes("place", "adds a clip from the clip bank; gives its id", &[ENTRY, BEAT, FILE_TRACK], |app, _, args| {
            let track = args.get("track").map(|id| app.track_index(id)).transpose()?;
            let entry: Uid = args.need("entry")?;
            let id = app.project.place_from_bank(entry, track, args.need("beat")?).ok_or_else(|| format!("no clip {} in the bank (get_song bank lists them)", entry.0))?;
            app.step("Add Clip from Bank");
            made(app, id)
        }),
        changes("remove_from_bank", "takes clips out of the clip bank; gives how many", &[ENTRIES], |app, _, args| {
            let removed = app.project.remove_from_bank(&args.need::<Vec<Uid>>("entries")?);
            if removed == 0 {
                return Err("none of those is in the bank (get_song bank lists them)".into());
            }
            app.step("Remove from Clip Bank");
            Ok(json!({ "removed": removed }).into())
        }),
        changes("open", "shows a clip in the editor, one on the timeline or in the Clip Launcher", &[CLIP], |app, _, args| {
            let id = app.clip_at(args)?.id;
            app.session.open_clip(&app.project, id, None);
            if app.project.slot_of(id).is_none() {
                app.session.selection.clips = [id].into();
            }
            done()
        }),
        changes("select", "selects clips and no others", &[CLIP_IDS], |app, _, args| {
            app.session.selection.clips = app.clips_at(args)?.into_iter().collect();
            done()
        }),
        changes("link", "has clips of the same content share it: what is changed in one changes in all; gives how many", &[CLIP_IDS], |app, _, args| {
            let clips = app.clips_at(args)?;
            link(app, &clips)
        }),
        changes("unlink", "gives clips a content of their own again", &[CLIP_IDS], |app, _, args| {
            let clips = app.clips_at(args)?;
            let unlinked = app.project.unlink_clips(&clips);
            if unlinked > 0 {
                app.step("Unlink Clips");
            }
            Ok(json!({ "unlinked": unlinked }).into())
        }),
        changes("link_identical", "links all clips of a track that are the same", &[TRACK], |app, _, args| {
            let clips: Vec<Uid> = app.project.tracks[app.track_at(args, "track")?].clips.iter().map(|c| c.id).collect();
            link(app, &clips)
        }),
        changes("set_file", "has an audio or video clip play another file; gives its new length", &[CLIP, PATH], |app, _, args| {
            let id = app.clip_at(args)?.id;
            media_mut(app, args)?.set_path(args.need("path")?);
            media::fit_length(&mut app.project, id, &mut app.video);
            app.step("Set Media");
            Ok(json!({ "length": app.clip_at(args)?.length }).into())
        }),
        changes("loop", "has a clip repeat a range, or with `on` all it plays, fitted to whole beats; else nothing", &[CLIP, LOOP, super::ON], |app, _, args| {
            let range: Option<(f64, f64)> = args.get("range");
            if range.is_some_and(|(start, end)| end <= start) {
                return Err("a loop ends after its start".into());
            }
            let bar = app.project.bar();
            let clip = app.clip_mut(args)?;
            match range {
                Some(_) => clip.set_loop(range),
                None => clip.set_looping(args.on("on"), Some(bar)),
            }
            app.did("Clip Loop")
        }),
        changes("choose_take", "has a part of a clip play one of its takes", &[CLIP, TAKE, IN_START, IN_END], |app, _, args| {
            let (take, start, end): (u32, f64, f64) = (args.need("take")?, args.need("start")?, args.need("end")?);
            let no_take = || format!("no take {take} (get_clips takes lists them)");
            match &mut app.clip_mut(args)?.content {
                ClipContent::Midi(m) if take == 0 || m.takes.iter().any(|t| t.id == take) => m.comp_range(take, start, end),
                ClipContent::Audio(m) if take == 0 || m.takes.iter().any(|t| t.id == take) => m.comp_range(take, start, end),
                ClipContent::Midi(_) | ClipContent::Audio(_) => return Err(no_take()),
                _ => return Err("not a MIDI or audio clip".into()),
            }
            app.did("Comp Takes")
        }),
    ],
};

/// The answer for a clip put on a track, which makes room for it there.
fn made(app: &mut App, clip: Uid) -> Did {
    app.project.settle(&[clip]);
    Ok(json!({ "clip": clip.0 }).into())
}

fn set_clip(app: &mut App, _: &eframe::egui::Context, args: &Args) -> Did {
    something(args, &SET_CLIP[1..])?;
    let id = app.clip_at(args)?.id;
    if app.project.slot_of(id).is_some() && ["start", "track", "muted"].iter().any(|k| args.raw(k).is_some()) {
        return Err("a clip in the launcher has no place on the timeline and isn't muted there: launcher move puts it in another slot".into());
    }
    if let Some(track) = args.get("track").map(|id| app.track_index(id)).transpose()? {
        if !app.project.tracks[track].takes_clips() {
            return Err(app.project.tracks[track].no_clips().into());
        }
        app.project.move_clip_to_track(id, track);
    }
    let clip = app.clip_mut(args)?;
    if let Some(db) = args.get("gain")
        && !clip.set_gain_db(None, db)
    {
        return Err("only an audio or video clip has a gain".into());
    }
    clip.name = args.get("name").unwrap_or_else(|| clip.name.clone());
    clip.start = args.get("start").unwrap_or(clip.start);
    clip.length = args.get("length").unwrap_or(clip.length);
    clip.muted = args.get("muted").unwrap_or(clip.muted);
    let fades: [Option<f64>; 2] = [args.get("fade_in"), args.get("fade_out")];
    if fades.iter().any(Option::is_some) && clip.kind() == ClipKind::Midi {
        return Err("notes don't fade".into());
    }
    clip.set_end_fades(fades[0], fades[1]);
    done()
}

fn link(app: &mut App, clips: &[Uid]) -> Did {
    let linked = app.project.link_clips(clips);
    if linked > 0 {
        app.step(format!("Link {linked} Clips"));
    }
    Ok(json!({ "linked": linked }).into())
}

/// What the audio or video clip given plays.
fn media_mut<'a>(app: &'a mut App, args: &Args) -> Result<&'a mut MediaRef, String> {
    match &mut app.clip_mut(args)?.content {
        ClipContent::Audio(m) | ClipContent::Video(m) => Ok(m),
        _ => Err("not an audio or video clip".into()),
    }
}

const CLIP_GAIN: Param = Param::new("gain", Kind::Number { least: crate::model::gain::OFF as f64, most: crate::model::gain::MOST as f64, unit: "dB" }, "How loud it is of its own; -60 is off");
const AFTER_EFFECTS: Param = Param::new("after_effects", Kind::Flag, "With the effects and their tail, on a new track below; what it is of is muted");
const SLICED: Param = Param::new("sliced", Kind::Flag, "By cutting it into slices, not changing its notes or frames");
const AT_CONTENT: Param = Param::new("at", Kind::any("beats of the content"), "Where in the clip").needed();

pub static RANGE: Tool<Run> = Tool {
    name: "clip_range",
    title: "A time range in a clip",
    about: "Copies, cuts, pastes and duplicates a range of time inside one clip.",
    open: false,
    actions: &[
        changes("copy", "copies the range; gives how long it is", &[CLIP, IN_START, IN_END], |app, _, args| {
            let (_, start, end) = in_song(app, args)?;
            copy_range(app, args, start, end, false)
        }),
        changes("cut", "copies the range and leaves a gap", &[CLIP, IN_START, IN_END, SLICED], |app, _, args| {
            let (id, start, end) = in_song(app, args)?;
            let sliced = args.on("sliced");
            let answer = copy_range(app, args, start, end, !sliced)?;
            app.project.silence_time(id, start, end, View::Alone, sliced);
            app.session.selection.prune(&app.project);
            app.step(if sliced { "Cut Time Sliced" } else { "Cut Time" });
            Ok(answer)
        }),
        changes("paste", "puts what was copied over what is there", &[CLIP, AT_CONTENT, SLICED], |app, _, args| {
            let board = app.session.range_clipboard.clone().ok_or("nothing copied")?;
            let clip = app.clip_at(args)?;
            let (id, at) = (clip.id, clip.start - clip.offset + args.need::<f64>("at")?);
            let sliced = args.on("sliced");
            if !app.project.paste_time_into(&board, id, at, sliced) {
                return Err("nothing to paste here".into());
            }
            app.did(if sliced { "Paste Time Sliced" } else { "Paste Time" })
        }),
        changes("duplicate", "repeats the range right after itself", &[CLIP, IN_START, IN_END, SLICED], |app, _, args| {
            let (id, start, end) = in_song(app, args)?;
            let sliced = args.on("sliced");
            app.project.duplicate_time_in(&[id], start, end, View::Alone, sliced).ok_or("nothing to duplicate")?;
            app.did(if sliced { "Duplicate Time Sliced" } else { "Duplicate Time" })
        }),
    ],
};

/// The clip an action is about, and where in the song the range of its content is, as with the clip
/// open on its own.
fn in_song(app: &App, args: &Args) -> Result<(Uid, f64, f64), String> {
    let clip = app.clip_at(args)?;
    let origin = clip.start - clip.offset;
    Ok((clip.id, origin + args.need::<f64>("start")?, origin + args.need::<f64>("end")?))
}

/// Copies a range that is `gone` from where it was, or not.
fn copy_range(app: &mut App, args: &Args, start: f64, end: f64, gone: bool) -> Did {
    let id = app.clip_at(args)?.id;
    let mut board = app.project.copy_time(&[id], start, end, View::Alone).ok_or_else(|| format!("clip {} doesn't play that part of its content", id.0))?;
    board.gone = gone;
    let length = board.length;
    app.session.range_clipboard = Some(board);
    Ok(json!({ "length": length }).into())
}

const SLICE: Param = Param::new("slice", Kind::Id, "A slice's id (get_clips slices)").needed();
const SLICE_IDS: Param = Param::new("slices", Kind::List(&Kind::Id), "The ids of slices").needed();
const RIGHT: Param = Param::new("right", Kind::Id, "The id of the slice after it").needed();
const EDGE: Param = Param::new("edge", Kind::Choice(|| vec!["start", "end"]), "Which end of it").needed();
const FADE: Param = Param::new("fade", Kind::Choice(|| vec!["in", "out"]), "Which of its fades").needed();
const SOURCE: Param = Param::new("source", Kind::any("beats"), "Where in the original it starts, as far as there is something to play").needed();

pub static SLICES: Tool<Run> = Tool {
    name: "clip_slices",
    title: "Slices of a clip",
    about: "Cuts a clip's content into slices and arranges them. Times are in beats of the content.",
    open: false,
    actions: &[
        changes("cut", "cuts there", &[CLIP, AT_CONTENT], |app, _, args| sliced(app, args, "Slice", |c| Ok(c.cut_slice(args.need("at")?)))),
        changes("remove", "takes a slice away", &[CLIP, SLICE], |app, _, args| sliced(app, args, "Delete Slice", |c| Ok(c.content.slices_mut().remove(args.need("slice")?)))),
        changes("move", "moves a slice to start there", &[CLIP, SLICE, AT_CONTENT], |app, _, args| {
            sliced(app, args, "Move Slice", |c| Ok(c.content.slices_mut().place(args.need("slice")?, args.need("at")?)))
        }),
        changes("duplicate", "copies a slice to start there", &[CLIP, SLICE, AT_CONTENT], |app, _, args| {
            sliced(app, args, "Duplicate Slice", |c| Ok(c.content.slices_mut().duplicate(args.need("slice")?, args.need("at")?).is_some()))
        }),
        changes("trim", "moves one end of a slice there", &[CLIP, SLICE, EDGE, AT_CONTENT], |app, _, args| {
            sliced(app, args, "Trim Slice", |c| {
                let (slices, id, at) = (c.content.slices_mut(), args.need("slice")?, args.need("at")?);
                Ok(if args.need::<String>("edge")? == "start" { slices.trim_start(id, at) } else { slices.trim_end(id, at) }.is_some())
            })
        }),
        changes("meet", "moves the line between two slices that touch", &[CLIP, SLICE, RIGHT, AT_CONTENT], |app, _, args| {
            sliced(app, args, "Trim Slices", |c| Ok(c.content.slices_mut().move_meeting(args.need("slice")?, args.need("right")?, args.need("at")?).is_some()))
        }),
        changes("slip", "has a slice, or without one the clip, play from elsewhere in the original, staying where it is", &[CLIP, Param { needed: false, ..SLICE }, SOURCE], |app, _, args| {
            if args.get::<u32>("slice").is_none() {
                let (file, spb) = (app.clip_at(args)?.file(), app.project.seconds_per_beat());
                let seconds = file.and_then(|f| app.video.info_blocking(&f)).map(|i| i.duration);
                app.clip_mut(args)?.slip(args.need("source")?, seconds, spb);
                return app.did("Slip Clip");
            }
            sliced(app, args, "Slip Slice", |c| Ok(c.content.slices_mut().slip(args.need("slice")?, args.need("source")?).is_some()))
        }),
        changes("reverse", "plays a slice backwards, or forwards again", &[CLIP, SLICE], |app, _, args| sliced(app, args, "Reverse", |c| Ok(c.content.slices_mut().flip(args.need("slice")?)))),
        changes("reverse_range", "plays a range of the clip backwards", &[CLIP, IN_START, IN_END], |app, _, args| {
            sliced(app, args, "Reverse", |c| {
                c.reverse_content(args.need("start")?, args.need("end")?);
                Ok(true)
            })
        }),
        changes("crossfade", "fades a slice into the one after it", &[CLIP, SLICE, RIGHT, LENGTH], |app, _, args| {
            sliced(app, args, "Crossfade", |c| Ok(c.content.slices_mut().crossfade(args.need("slice")?, args.need("right")?, args.need("length")?).is_some()))
        }),
        changes("fade", "sets how long a slice fades in or out; without one, what the clip plays, in every pass of its loop", &[CLIP, Param { needed: false, ..SLICE }, FADE, LENGTH], |app, _, args| {
            sliced(app, args, "Fade", |c| {
                let length = Some(args.need("length")?);
                let (fade_in, fade_out) = if args.need::<String>("fade")? == "in" { (length, None) } else { (None, length) };
                match args.get("slice") {
                    Some(slice) => Ok(c.set_slice_fades(slice, fade_in, fade_out)),
                    None => {
                        c.set_fades(fade_in, fade_out);
                        Ok(c.kind() != ClipKind::Midi)
                    }
                }
            })
        }),
        changes("gain", "sets how loud slices of a sound are, on top of the clip", &[CLIP, SLICE_IDS, Param { needed: true, ..CLIP_GAIN }], |app, _, args| {
            let (ids, db) = (args.need::<Vec<u32>>("slices")?, args.need("gain")?);
            sliced(app, args, "Slice Gain", |c| Ok(ids.iter().all(|id| c.gain_db(Some(*id)).is_some()) && ids.iter().all(|id| c.set_gain_db(Some(*id), db))))
        }),
        changes("join", "makes slices one; gives its id", &[CLIP, SLICE_IDS], |app, _, args| {
            let joined = app.clip_mut(args)?.join_slices(&args.need::<Vec<u32>>("slices")?).ok_or("those slices can't be joined: fewer than two, or a file's that don't play on from each other, which take the clips tool's join of the time they are in")?;
            app.step("Join Slices");
            Ok(json!({ "slice": joined }).into())
        }),
        changes("link", "has slices play the same part of the original as `slice`", &[CLIP, SLICE, SLICE_IDS], |app, _, args| {
            sliced(app, args, "Link Slices", |c| Ok(c.content.slices_mut().link(args.need("slice")?, &args.need::<Vec<u32>>("slices")?)))
        }),
        changes("unlink", "gives slices a part of their own", &[CLIP, SLICE_IDS], |app, _, args| sliced(app, args, "Unlink Slices", |c| Ok(c.unlink_slices(args.need::<Vec<u32>>("slices")?)))),
        changes("copy", "copies slices, to paste in this clip or another; gives how many", &[CLIP, SLICE_IDS], |app, _, args| {
            app.session.slice_clipboard = app.clip_at(args)?.copy_slices(&args.need("slices")?);
            Ok(json!({ "copied": app.session.slice_clipboard.slices.len() }).into())
        }),
        changes("paste", "puts the copied slices there", &[CLIP, AT_CONTENT], |app, _, args| {
            let board = app.session.slice_clipboard.clone();
            sliced(app, args, "Paste Slices", |c| Ok(!c.paste_slices(&board, args.need("at")?).is_empty()))
        }),
        changes("clear", "makes the clip whole again", &[CLIP], |app, _, args| {
            sliced(app, args, "Clear Slices", |c| {
                let slices = c.content.slices_mut();
                let any = !slices.is_empty();
                slices.clear();
                Ok(any)
            })
        }),
    ],
};

/// Does something to the slices of a clip, which says whether there was anything to do, as `step`.
fn sliced(app: &mut App, args: &Args, step: &str, act: impl FnOnce(&mut Clip) -> Result<bool, String>) -> Did {
    if !act(app.clip_mut(args)?)? {
        return Err("nothing to do: there is no such slice (get_clips slices lists them), or it can't".into());
    }
    app.did(step)
}

pub(super) const FILE_TAKE: Param = Param::new("take", TAKE.kind, "The take whose file it is (get_clips takes); the clip's own file without it");
const SUNG: Param = Param::new("notes", Kind::List(&Kind::from_zero("seconds")), "Which notes, each by a moment in it, as its start (get_clips sung)").needed();
const SUNG_OR_ALL: Param = Param { needed: false, about: "Which notes, each by a moment in it, as its start (get_clips sung); all without it", ..SUNG };
const SECOND: Param = Param::new("second", Kind::from_zero("seconds"), "Where in the file").needed();
const PITCH_TO: Param = Param::new("pitch", Kind::within(0.0, 127.0), "The MIDI note number to sing it at, between notes too: 60.5 is a quarter tone over middle C");
const PITCH_BY: Param = Param::new("shift", Kind::Number { least: -melody::SHIFT, most: melody::SHIFT, unit: "semitones" }, "Instead of pitch: how far from where it was sung");
const DRIFT: Param = Param::new("drift", Kind::within(0.0, melody::KEPT), "How much is left of how it wanders off its pitch slowly: 1 as sung, 0 none");
const VIBRATO: Param = Param::new("vibrato", Kind::within(0.0, melody::KEPT), "How much is left of its vibrato: 1 as sung, 0 none");
const FORMANT: Param = Param::new("formant", Kind::Number { least: -melody::FORMANT, most: melody::FORMANT, unit: "semitones" }, "How far its formants, which stay when it is moved, are moved");
const NOTE_GAIN: Param = Param::new("gain", Kind::Number { least: -melody::GAIN, most: melody::GAIN, unit: "dB" }, "How much louder it is");
const AMOUNT: Param = Param::new("amount", Kind::within(0.0, 1.0), "How much of the way each goes; all of it without");
const EVEN: Param = Param::new("even", Kind::within(0.0, 1.0), "How much of its drift goes; none without");
const NEAREST: Param = Param::new("nearest", Kind::Choice(|| vec!["scale", "semitones"]), "The nearest of what: the song's scale, as without it, or all semitones");

pub static PITCH: Tool<Run> = Tool {
    name: "clip_pitch",
    title: "Notes sung in a clip",
    about: "Edits the pitch of the notes sung or played, one at a time, in an audio clip's file. The file stays as it is.",
    open: false,
    actions: &[
        changes("set", "sets the notes' pitch and how they are sung, what is given of it", &[CLIP, SUNG, FILE_TAKE, PITCH_TO, PITCH_BY, DRIFT, VIBRATO, FORMANT, NOTE_GAIN], |app, _, args| {
            something(args, &[PITCH_TO, PITCH_BY, DRIFT, VIBRATO, FORMANT, NOTE_GAIN])?;
            let (to, by): (Option<f64>, Option<f64>) = (args.get("pitch"), args.get("shift"));
            let (drift, vibrato, formant, gain) = (args.get("drift"), args.get("vibrato"), args.get("formant"), args.get("gain"));
            let (at, melody) = (args.need::<Vec<f64>>("notes")?, melody_of(app, args)?);
            repitched(app, args, "Edit Pitch", |edits| {
                edits.change(&melody.notes, &at, |n| {
                    n.edit.shift = by.unwrap_or(n.edit.shift);
                    to.into_iter().for_each(|to| n.move_to(to));
                    n.edit.drift = drift.unwrap_or(n.edit.drift);
                    n.edit.vibrato = vibrato.unwrap_or(n.edit.vibrato);
                    n.edit.formant = formant.unwrap_or(n.edit.formant);
                    n.edit.gain = gain.unwrap_or(n.edit.gain);
                })
            })
        }),
        changes("correct", "pulls the notes to the nearest ones", &[CLIP, SUNG_OR_ALL, FILE_TAKE, AMOUNT, EVEN, NEAREST], |app, _, args| {
            let melody = melody_of(app, args)?;
            let by = Correction { amount: args.get("amount").unwrap_or(1.0), drift: args.get("even").unwrap_or(0.0) };
            let scale = args.get::<String>("nearest").is_none_or(|to| to == "scale");
            let (id, take) = (app.clip_at(args)?.id, args.get("take").unwrap_or(0));
            let notes = sung(app, id, take, &melody);
            let at = args.get("notes").unwrap_or_else(|| notes.iter().map(|n| n.0.start).collect::<Vec<f64>>());
            let scales: Vec<(f64, u16)> = notes.iter().map(|(n, at)| (n.start, at.filter(|_| scale).map_or(0xfff, |at| app.project.scale_in(id, at)))).collect();
            repitched(app, args, "Correct Pitch", |edits| edits.correct(&melody.notes, &at, by, |n| scales.iter().find(|s| s.0 == n.start).map_or(0xfff, |s| s.1)))
        }),
        changes("split", "cuts a note in two there", &[CLIP, SECOND, FILE_TAKE], |app, _, args| {
            let (at, melody) = (args.need("second")?, melody_of(app, args)?);
            repitched(app, args, "Split Sung Note", |edits| edits.split(&melody, at).is_some())
        }),
        changes("join", "makes one note of those given and all between them", &[CLIP, SUNG, FILE_TAKE], |app, _, args| {
            let (at, melody) = (args.need::<Vec<f64>>("notes")?, melody_of(app, args)?);
            repitched(app, args, "Join Sung Notes", |edits| edits.join(&melody, &at).is_some())
        }),
        changes("reset", "has notes be as they were sung and found again", &[CLIP, SUNG_OR_ALL, FILE_TAKE], |app, _, args| {
            let at: Option<Vec<f64>> = args.get("notes");
            repitched(app, args, "Reset Pitch", |edits| match at {
                Some(at) => edits.reset(&at),
                None => !std::mem::take(edits).is_empty(),
            })
        }),
    ],
};

/// What is sung in the file of the take given, once it is found.
pub(super) fn melody_of(app: &mut App, args: &Args) -> Result<std::sync::Arc<Melody>, String> {
    let path = match (&app.clip_at(args)?.content, args.get("take").unwrap_or(0)) {
        (ClipContent::Audio(m) | ClipContent::Video(m), take) => m.take_file(take).ok_or("no such take, or it has no file")?.0.to_path_buf(),
        _ => return Err("not an audio or video clip".into()),
    };
    match app.video.audio_error(&path) {
        Some(error) => Err(error),
        None => app.video.melody(&path).ok_or_else(|| super::ANALYSING.into()),
    }
}

/// The notes of take `take`'s file as clip `id` has them, each with where in its content it is first
/// heard, if it is.
pub(super) fn sung(app: &App, id: Uid, take: u32, melody: &Melody) -> Vec<(PitchNote, Option<f64>)> {
    let Some(clip) = app.project.clip(id) else { return Vec::new() };
    let (ClipContent::Audio(m) | ClipContent::Video(m)) = &clip.content else { return Vec::new() };
    let (a, b) = clip.visible_content();
    let heard = m.sung(take, melody, a, b - a, app.project.seconds_per_beat());
    let at = |n: &PitchNote| heard.iter().filter(|s| s.note.start == n.start).map(|s| s.start).min_by(f64::total_cmp);
    m.pitch_of(take).map_or_else(Vec::new, |edits| edits.notes(&melody.notes).into_iter().map(|n| (n, at(&n))).collect())
}

/// Does something to the notes a clip changes of the take's file given, which says whether there was
/// anything to do, as `step`.
fn repitched(app: &mut App, args: &Args, step: &str, act: impl FnOnce(&mut PitchEdits) -> bool) -> Did {
    let take = args.get("take").unwrap_or(0);
    if !media_mut(app, args)?.pitch_of_mut(take).is_some_and(act) {
        return Err("nothing to do: there are no such notes (get_clips sung lists them), or they can't".into());
    }
    app.did(step)
}

const STRETCH: Param = Param::new("mode", Kind::Choice(|| StretchMode::ALL.into_iter().map(|m| m.key()).collect()), "How its sound is stretched: beats keeps hits, tonal chords, repitch is as tape does it").needed();
const FILE_TEMPO: Param = Param::new("bpm", Kind::Number { least: 1.0, most: 1000.0, unit: "beats per minute" }, "The tempo its file is in");
const FOUND: Param = Param::new("found", Kind::Flag, "Instead of bpm: the tempo found in the file");
const PICTURE: Param = Param::new("picture", Kind::Choice(|| PictureMode::ALL.into_iter().map(|m| m.key()).collect()), "What a slowed video shows between frames: the last, a blend, or what moved").needed();
const STRENGTH: Param = Param::new("strength", Kind::within(0.0, 1.0), "How far the hits go to the grid; all the way without it");
const MARKER: Param = Param::new("marker", Kind::Id, "A stretch marker's id (get_clips markers)").needed();

pub static TIMING: Tool<Run> = Tool {
    name: "clip_timing",
    title: "Timing and stretching",
    about: "Stretches audio, video and animation clips and puts their beats where they belong.",
    open: false,
    actions: &[
        changes("mode", "sets how a clip's sound is stretched", &[CLIP, STRETCH], |app, _, args| {
            media_mut(app, args)?.stretch = StretchMode::from_key(&args.need::<String>("mode")?).ok_or("no such mode")?;
            app.did("Stretch Mode")
        }),
        changes("tempo", "stretches the whole file to the song from the tempo it is in; without either, not at all; gives that tempo", &[CLIP, FILE_TEMPO, FOUND], tempo),
        changes("length", "stretches a clip from its start to that length", &[CLIP, Param { about: "How long it is to be", ..CLIP_LENGTH }.needed()], |app, _, args| {
            let seconds_per_beat = app.project.seconds_per_beat();
            let clip = app.clip_mut(args)?;
            if clip.kind() == ClipKind::Midi {
                return Err("a MIDI clip has nothing to stretch".into());
            }
            clip.stretch_to(args.need("length")?, seconds_per_beat);
            app.did("Stretch Clip")
        }),
        changes("picture", "sets what a slowed video clip shows between two frames", &[CLIP, PICTURE], |app, _, args| {
            let ClipContent::Video(m) = &mut app.clip_mut(args)?.content else { return Err("not a video clip".into()) };
            m.picture = PictureMode::from_key(&args.need::<String>("picture")?).ok_or("no such mode")?;
            app.did("Picture Mode")
        }),
        changes("quantize", "moves the hits of an audio clip to the grid that is set; gives how many stretch markers that took", &[CLIP, STRENGTH], |app, _, args| {
            let hits = app.video.transients(&app.media_at(args)?).ok_or(super::ANALYSING)?;
            let (grid, seconds_per_beat, strength) = (app.grid(), app.project.seconds_per_beat(), args.get("strength").unwrap_or(1.0));
            let clip = app.clip_mut(args)?;
            let end = clip.offset + clip.length;
            let mut markers = 0;
            clip.retime(seconds_per_beat, |m, origin| markers = m.quantize(&hits, end, grid, strength, seconds_per_beat, origin));
            app.step("Quantize Audio");
            Ok(json!({ "markers": markers }).into())
        }),
        changes("warp_to_grid", "puts the beats found in its file on the song's; gives the tempo found", &[CLIP], |app, _, args| {
            let grid = app.video.beat_grid(&app.media_at(args)?).ok_or(super::ANALYSING)?.ok_or("no steady tempo found")?;
            let (beats_per_bar, seconds_per_beat) = (app.project.beats_per_bar, app.project.seconds_per_beat());
            app.clip_mut(args)?.retime(seconds_per_beat, |m, origin| m.warp_to_beats(&grid.beats, Some(grid.downbeat(beats_per_bar as usize)), grid.bpm, beats_per_bar, origin));
            app.step("Warp to Grid");
            Ok(json!({ "bpm": super::round(grid.bpm) }).into())
        }),
        changes("add_marker", "puts a stretch marker there; gives its id", &[CLIP, AT_CONTENT], |app, _, args| {
            let seconds_per_beat = app.project.seconds_per_beat();
            let clip = app.clip_mut(args)?;
            let end = clip.offset + clip.length;
            let marker = clip.content.add_warp_marker(args.need("at")?, end, seconds_per_beat).ok_or("none can be there: only audio, video and animation clips have them")?;
            app.step("Add Stretch Marker");
            Ok(json!({ "marker": marker }).into())
        }),
        changes("move_marker", "moves what a stretch marker holds there", &[CLIP, MARKER, AT_CONTENT], |app, _, args| {
            let marker = args.need("marker")?;
            let content = &mut app.clip_mut(args)?.content;
            if !content.warp_markers().is_some_and(|markers| markers.iter().any(|m| m.id == marker)) {
                return Err(format!("no marker {marker} (get_clips markers lists them)"));
            }
            content.move_warp_marker(marker, args.need("at")?);
            app.did("Warp")
        }),
        changes("remove_marker", "takes a stretch marker away", &[CLIP, MARKER], |app, _, args| {
            if !app.clip_mut(args)?.content.remove_warp_marker(args.need("marker")?) {
                return Err("no such marker, or one of only two, which stretching needs".into());
            }
            app.did("Remove Stretch Marker")
        }),
    ],
};

fn tempo(app: &mut App, _: &eframe::egui::Context, args: &Args) -> Did {
    let path = app.media_at(args);
    let song = app.project.tempo;
    let tempo: Option<f64> = match (args.get("bpm"), args.on("found")) {
        (Some(_), true) => return Err("either bpm or found".into()),
        (bpm, false) => {
            media_mut(app, args)?;
            bpm
        }
        (None, true) => {
            let path = path?;
            let grid = app.video.beat_grid(&path).ok_or(super::ANALYSING)?;
            let found = crate::model::tempo_of(grid.map(|g| g.bpm), crate::model::named_tempo(&path)).ok_or("no tempo found in the file")?;
            let duration = app.video.audio(&path).map_or(0.0, |b| b.duration());
            Some(crate::model::fit_tempo(found, duration, song))
        }
    };
    app.clip_mut(args)?.retime(crate::model::seconds_per_beat(song), |m, _| m.tempo = tempo);
    app.step(if tempo.is_some() { "Stretch Clip" } else { "Unstretch" });
    Ok(json!({ "file_tempo": tempo.map(super::round) }).into())
}

const TIME_TRACKS: Param = Param { about: "The tracks it takes the clips of, by their ids", ..TRACK_IDS };
const LANES: Param = Param::new("lanes", Kind::List(&Kind::Fields(&[ANY_TRACK, LANE])), "The automation lanes it takes the curves of").needed();
const LANE: Param = Param::new("lane", Kind::INDEX, "A lane's index in its track (get_song automation)").needed();
const PASTE_AT: Param = Param { needed: false, about: "Where; without it at the time selection, else the playhead", ..BEAT };
const TOOL: Param = Param::new("tool", Kind::Choice(|| crate::session::Tool::ALL.into_iter().map(|(t, _)| t.key()).collect()), "What the mouse does in the arrangement and the editors").needed();
const GRID: Param = Param::new("grid", Kind::Text, "Off, Auto, a note value from 1/1 to 1/32, with D for dotted or T for triplets (1/8T), finer or coarser").needed();
const STEP: Param = Param::new("step", Kind::INDEX, "A step of the history (get_song history); 0 is before the first").needed();

pub static EDIT: Tool<Run> = Tool {
    name: "edit",
    title: "Edit",
    about: "Selects time in the arrangement and works on it, as the Edit menu does, and goes back and forth in the undo history.",
    open: false,
    actions: &[
        changes("undo", "takes the last step back", &[], |app, _, _| {
            app.undo();
            done()
        }),
        changes("redo", "takes a step again that was taken back", &[], |app, _, _| {
            app.redo();
            done()
        }),
        changes("go_to_step", "has the project as it was after that step", &[STEP], |app, _, args| {
            app.go_to_step(args.need("step")?)?;
            done()
        }),
        changes("select_time", "selects a time on tracks", &[START, END, TIME_TRACKS], |app, _, args| {
            let tracks = app.tracks_at(args)?;
            select_time(app, args, tracks.into_iter().collect(), BTreeSet::new())
        }),
        changes("select_lane_time", "selects a time on automation lanes", &[START, END, LANES], |app, _, args| {
            #[derive(serde::Deserialize)]
            struct On {
                track: Uid,
                lane: usize,
            }
            let lanes: Vec<On> = args.need("lanes")?;
            if let Some(gone) = lanes.iter().find(|on| app.project.track(on.track).is_none_or(|t| on.lane >= t.automation.len())) {
                return Err(format!("no lane {} on a track {} (get_song automation lists them)", gone.lane, gone.track.0));
            }
            select_time(app, args, BTreeSet::new(), lanes.into_iter().map(|on| (on.track, on.lane)).collect())
        }),
        changes("copy", "copies the selected time, clips or automation; tells what", &[], |app, _, _| {
            let board = crate::ops::copy(&app.project, &app.session.selection);
            copied(app, board)
        }),
        changes("cut", "copies and deletes it", &[], |app, _, _| {
            let board = crate::ops::cut(&mut app.project, &mut app.session.selection);
            let answer = copied(app, board)?;
            app.step("Cut");
            Ok(answer)
        }),
        changes("paste", "puts what was copied in the arrangement", &[PASTE_AT], |app, _, args| {
            let board = app.session.clipboard.clone().ok_or("nothing copied")?;
            let selection = &mut app.session.selection;
            let at = args.get("beat").unwrap_or(selection.time.map_or(app.session.transport.playhead, |t| t.start));
            if !board.lanes.is_empty() {
                return match crate::ops::paste_lanes(&mut app.project, selection, &board, at) {
                    true => app.did("Paste Automation"),
                    false => Err("select an automation lane to paste into".into()),
                };
            }
            if crate::ops::paste(&mut app.project, selection, &board, at).is_empty() {
                return Err("nowhere to paste".into());
            }
            app.did("Paste")
        }),
        changes("delete_time", "deletes what is in the selected time", &[], |app, _, _| {
            let step = crate::ops::delete_time(&mut app.project, &mut app.session.selection);
            on_time(app, step)
        }),
        changes("duplicate_time", "repeats the selected time after itself", &[], |app, _, _| {
            let step = crate::ops::duplicate_time(&mut app.project, &mut app.session.selection);
            on_time(app, step)
        }),
        changes("join", "makes the clips in the selected time one on each track; gives their ids. Slices become one; if that takes a file, get_state bouncing tells when it is written", &[], |app, _, _| {
            let Some(step) = crate::ops::join_time(&mut app.project, &mut app.session)? else { return Ok(json!({ "writing": true }).into()) };
            app.step(step);
            Ok(json!({ "clips": app.session.selection.clips }).into())
        }),
        changes("split", "splits clips at the ends of the selected time, else the selected clips at the playhead", &[], |app, _, _| {
            let selection = &mut app.session.selection;
            let step = match selection.time {
                Some(_) => crate::ops::split_time(&mut app.project, selection),
                None => crate::ops::split_at_playhead(&mut app.project, selection, app.session.transport.playhead),
            };
            on_time(app, step)
        }),
        changes("slice", "splits one clip there", &[CLIP, BEAT], |app, _, args| {
            let clip = app.clip_at(args)?.id;
            let step = crate::ops::slice(&mut app.project, &mut app.session.selection, Some(clip), args.need("beat")?, false);
            on_time(app, step)
        }),
        changes("bounce", "renders the selected time or clips to a file, in their place; get_state tells when done", &[AFTER_EFFECTS], |app, _, args| {
            app.session.bounce_request = Some(if args.on("after_effects") { Bounce::PostFx } else { Bounce::PreFx });
            done()
        }),
        changes("sample", "gives a file of what an audio or video clip plays, to load in a device: its path comes in get_state mms_said", &[CLIP], |app, _, args| {
            let clip = app.clip_at(args)?;
            if !crate::clip_sample::sounds(clip) {
                return Err("only audio and video clips play a file to take as a sample".into());
            }
            let clip = clip.id;
            app.session.sample_requests.push(clip);
            Ok(json!({ "making": true }).into())
        }),
        changes("tool", "picks the mouse's tool", &[TOOL], |app, _, args| {
            app.session.tool = crate::session::Tool::from_key(&args.need::<String>("tool")?).ok_or("no such tool")?;
            done()
        }),
        changes("grid", "sets the grid that edits snap to", &[GRID], |app, _, args| {
            use crate::session::Grid;
            let (grid, last) = (app.session.grid, app.session.last_grid);
            app.session.grid = match args.need::<String>("grid")?.as_str() {
                "finer" => grid.finer(last),
                "coarser" => grid.coarser(last),
                text => Grid::parse(text).ok_or_else(|| format!("no grid {text}: Off, Auto, 1/1 to 1/32, 1/8D, 1/8T, finer or coarser"))?,
            };
            if app.session.grid != Grid::Off {
                app.session.last_grid = app.session.grid;
            }
            done()
        }),
    ],
};

fn select_time(app: &mut App, args: &Args, tracks: BTreeSet<Uid>, lanes: BTreeSet<(Uid, usize)>) -> Did {
    let (start, end): (f64, f64) = (args.need("start")?, args.need("end")?);
    let selection = &mut app.session.selection;
    selection.time = Some(TimeSelection { start: start.min(end), end: start.max(end) });
    (selection.time_tracks, selection.time_lanes) = (tracks, lanes);
    // Picked slices would take its keys, as in the editor.
    app.session.slices = None;
    done()
}

fn copied(app: &mut App, board: Option<crate::ops::Clipboard>) -> Did {
    let board = board.ok_or("nothing selected")?;
    let what = board.describe();
    app.session.clipboard = Some(board);
    Ok(json!({ "copied": what }).into())
}

/// The answer of what works on the selected time and tells what it did, if there was anything to do.
fn on_time(app: &mut App, step: Option<&'static str>) -> Did {
    let step = step.ok_or("nothing to do there")?;
    app.step(step);
    Ok(json!({ "did": step }).into())
}

impl App {
    /// The grid edits snap to, a sixteenth where that is off.
    pub(super) fn grid(&self) -> f64 {
        match self.session.snap() {
            Snap::Grid(grid) => grid,
            Snap::Off => 0.25,
        }
    }
}

const POINT: Param = Param::new("point", Kind::INDEX, "A point's index in the lane").needed();
const VALUE: Param = Param::new("value", Kind::within(0.0, 1.0), "The value there, from the lowest to the highest");
/// What a point is changed to: what isn't given stays.
pub(super) const POINT_BEAT: Param = Param { needed: false, about: "Where the point goes", ..BEAT };
pub(super) const POINT_VALUE: Param = VALUE;
pub(super) const SHAPE: Param = Param::new("shape", Kind::Choice(|| AutomationShape::ALL.into_iter().map(|s| s.key()).collect()), "How it goes from this point to the next");
pub(super) const TENSION: Param = Param::new("tension", Kind::within(-1.0, 1.0), "How far that bends");
pub(super) const HANDLES: Param = Param::new("handles", Kind::Numbers(&["x1", "y1", "x2", "y2"]), "A bezier shape's two handles: x from 0 to 1 of the way to the next point, y a value");

pub static AUTOMATION: Tool<Run> = Tool {
    name: "automation",
    title: "Automation",
    about: "Draws how a track's volume, pan and device parameters change over the song. get_song automation tells the lanes and points.",
    open: false,
    actions: &[
        changes("add_lane", "gives a parameter a lane, or the one it has; gives its index", &[ANY_TRACK, TARGET, TARGET_RETURN, TARGET_DEVICE, PARAM], |app, _, args| {
            let target = app.moving_target(args, app.any_track(args)?)?;
            let track = app.any_track_mut(args)?;
            let lane = track.ensure_lane(target);
            track.automation_open = true;
            Ok(json!({ "lane": lane }).into())
        }),
        changes("add_point", "adds a point; gives its index", &[ANY_TRACK, LANE, BEAT, VALUE.needed()], |app, _, args| Ok(json!({ "point": lane_mut(app, args)?.insert(new_point(args)?) }).into())),
        changes("set_point", "changes what is given of a point", &[ANY_TRACK, LANE, POINT, POINT_BEAT, POINT_VALUE, SHAPE, TENSION, HANDLES], |app, _, args| {
            let lane = lane_mut(app, args)?;
            edit_point(super::point_mut(&mut lane.points, args)?, args)?;
            lane.sort();
            done()
        }),
        changes("remove_point", "takes a point away", &[ANY_TRACK, LANE, POINT], |app, _, args| {
            remove_point(&mut lane_mut(app, args)?.points, args)?;
            done()
        }),
        changes("show", "shows the automation in the arrangement, or hides it", &[ON.needed()], |app, _, args| {
            app.session.show_automation = args.on("on");
            done()
        }),
        changes("open_lanes", "opens or closes the lanes of every track", &[ON.needed()], |app, _, args| {
            let open = crate::ops::expand_automation(&mut app.project, &mut app.session.show_automation, Some(args.on("on"))).ok_or("no track has automation lanes")?;
            app.did(if open { "Expand All Automation" } else { "Collapse All Automation" })
        }),
    ],
};

fn lane_mut<'a>(app: &'a mut App, args: &Args) -> Result<&'a mut AutomationLane, String> {
    let lane: usize = args.need("lane")?;
    app.any_track_mut(args)?.automation.get_mut(lane).ok_or_else(|| format!("no lane {lane} (get_song automation lists them)"))
}
