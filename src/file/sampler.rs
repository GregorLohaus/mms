//! What a Sampler plays, as a project's file and a preset's have it:
//!
//! ```xml
//! <sampler plays="slices">                        zones where it doesn't say
//!   <zone id="3" media="…" file="Piano C3.wav" root="60" keys="58 61" velocities="1 80"/>
//!   <loop media="…" file="Beat.wav" cuts="hand" at="0.25 0.5"/>
//! </sampler>
//! ```
//!
//! Zones say only what is otherwise than a new one's, and times are in seconds of the file.

use super::xml::Element;
use crate::model::MediaRef;
use crate::model::sampler::{Cuts, LoopMode, Play, Sampler, Slicing, Zone};

fn pair(of: [u8; 2]) -> String {
    format!("{} {}", of[0], of[1])
}

fn read_pair(el: &Element, key: &str, default: [u8; 2]) -> Result<[u8; 2], String> {
    let Some(text) = el.get(key) else { return Ok(default) };
    let read = text.split_once(' ').and_then(|(a, b)| Some([a.parse().ok()?, b.parse().ok()?]));
    read.ok_or_else(|| format!("<{}> has an invalid \"{key}\": {text}", el.name))
}

/// `el` with the file it plays, as `media` writes one.
fn with_media(el: Element, file: &Option<MediaRef>, media: impl Fn(Element, &MediaRef) -> Element) -> Element {
    match file {
        Some(file) => media(el, file),
        None => el,
    }
}

/// What a zone's settings are called, in a file and as a command sets them.
const SETTINGS: [&str; 18] = ["root", "keys", "keyFade", "velocities", "velocityFade", "tune", "track", "gain", "pan", "start", "end", "loop", "loopStart", "loopEnd", "loopFade", "robin", "choke", "play"];

/// `zone`'s settings but its file, those that are otherwise than a new one's.
pub fn settings(zone: &Zone) -> Vec<(String, String)> {
    zone_element(zone, |el, _| el).attrs
}

/// Sets what is called `name` of `zone` to `value` as a file has it, or back to a new one's.
pub fn set(zone: &mut Zone, name: &str, value: Option<&str>) -> Result<(), String> {
    if !SETTINGS.contains(&name) {
        return Err(format!("a zone has no {name}: {}", SETTINGS.join("|")));
    }
    let mut el = zone_element(zone, |el, _| el);
    el.attrs.retain(|(key, _)| key != name);
    el = el.attr_opt(name, value);
    let known = match (name, value) {
        ("loop", Some(value)) => LoopMode::from_key(value).is_some(),
        ("play", Some(value)) => Play::from_key(value).is_some(),
        _ => true,
    };
    if !known {
        let all = if name == "loop" { LoopMode::ALL.map(LoopMode::key).to_vec() } else { Play::ALL.map(Play::key).to_vec() };
        return Err(format!("expected {}", all.join("|")));
    }
    *zone = Zone { media: zone.media.clone(), ..read_zone(&el, |_| None)? };
    Ok(())
}

fn zone_element(z: &Zone, media: impl Fn(Element, &MediaRef) -> Element) -> Element {
    let new = Zone::default();
    with_media(Element::new("zone").attr("id", z.id), &z.media, media)
        .attr("root", z.root)
        .attr("keys", pair(z.keys))
        .attr_opt("keyFade", (z.key_fade != new.key_fade).then(|| pair(z.key_fade)))
        .attr_opt("velocities", (z.velocities != new.velocities).then(|| pair(z.velocities)))
        .attr_opt("velocityFade", (z.velocity_fade != new.velocity_fade).then(|| pair(z.velocity_fade)))
        .attr_opt("tune", (z.tune != new.tune).then_some(z.tune))
        .attr_opt("track", (z.track != new.track).then_some(z.track))
        .attr_opt("gain", (z.gain != new.gain).then_some(z.gain))
        .attr_opt("pan", (z.pan != new.pan).then_some(z.pan))
        .attr_opt("start", (z.start != new.start).then_some(z.start))
        .attr_opt("end", z.end)
        .attr_opt("loop", (z.looping != new.looping).then(|| z.looping.key()))
        .attr_opt("loopStart", (z.loop_start != new.loop_start).then_some(z.loop_start))
        .attr_opt("loopEnd", z.loop_end)
        .attr_opt("loopFade", (z.loop_fade != new.loop_fade).then_some(z.loop_fade))
        .attr_opt("robin", (z.robin != new.robin).then_some(z.robin))
        .attr_opt("choke", (z.choke != new.choke).then_some(z.choke))
        .attr_opt("play", (z.play != new.play).then(|| z.play.key()))
}

pub(super) fn element(sampler: &Sampler, media: impl Fn(Element, &MediaRef) -> Element + Copy) -> Element {
    let zones = sampler.zones.iter().map(|z| zone_element(z, media));
    let s = &sampler.slicing;
    let sliced = (*s != Slicing::default()).then(|| {
        with_media(Element::new("loop"), &s.media, media)
            .attr("cuts", s.cuts.key())
            .attr("sensitivity", s.sensitivity)
            .attr("parts", s.parts)
            .attr_opt("at", (!s.hand.is_empty()).then(|| s.hand.iter().map(f64::to_string).collect::<Vec<_>>().join(" ")))
            .attr("first", s.first)
            .attr_opt("whole", s.whole.then_some(true))
    });
    Element::new("sampler").attr_opt("plays", sampler.slices.then_some("slices")).children(zones).children(sliced)
}

fn read_zone(el: &Element, media: impl Fn(&Element) -> Option<MediaRef>) -> Result<Zone, String> {
    let new = Zone::default();
    let optional = |key: &str| el.get(key).map(|_| el.parse::<f64>(key)).transpose();
    let mut zone = Zone {
        id: el.parse("id")?,
        media: media(el),
        root: el.parse_or("root", new.root)?,
        tune: el.parse_or("tune", new.tune)?,
        track: el.parse_or("track", new.track)?,
        keys: read_pair(el, "keys", new.keys)?,
        key_fade: read_pair(el, "keyFade", new.key_fade)?,
        velocities: read_pair(el, "velocities", new.velocities)?,
        velocity_fade: read_pair(el, "velocityFade", new.velocity_fade)?,
        gain: el.parse_or("gain", new.gain)?,
        pan: el.parse_or("pan", new.pan)?,
        start: el.parse_or("start", new.start)?,
        end: optional("end")?,
        looping: el.get("loop").and_then(LoopMode::from_key).unwrap_or_default(),
        loop_start: el.parse_or("loopStart", new.loop_start)?,
        loop_end: optional("loopEnd")?,
        loop_fade: el.parse_or("loopFade", new.loop_fade)?,
        robin: el.parse_or("robin", new.robin)?,
        choke: el.parse_or("choke", new.choke)?,
        play: el.get("play").and_then(Play::from_key).unwrap_or_default(),
    };
    zone.tidy();
    Ok(zone)
}

pub(super) fn read(el: &Element, media: impl Fn(&Element) -> Option<MediaRef> + Copy) -> Result<Sampler, String> {
    let new = Slicing::default();
    let slicing = match el.find("loop") {
        Some(l) => Slicing {
            media: media(l),
            cuts: l.get("cuts").and_then(Cuts::from_key).unwrap_or_default(),
            sensitivity: l.parse_or("sensitivity", new.sensitivity)?.clamp(0.0, 1.0),
            parts: l.parse_or("parts", new.parts)?.clamp(1, crate::model::sampler::MOST_SLICES),
            hand: l.get("at").unwrap_or_default().split_whitespace().filter_map(|t| t.parse::<f64>().ok()).filter(|t| t.is_finite() && *t >= 0.0).collect(),
            first: l.parse_or("first", new.first)?.min(127),
            whole: l.parse_or("whole", false)?,
        },
        None => new,
    };
    Ok(Sampler { slices: el.get("plays") == Some("slices"), zones: el.all("zone").map(|z| read_zone(z, media)).collect::<Result<_, _>>()?, slicing })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::{document, from_bytes, read_document, to_bytes};
    use crate::history::History;
    use crate::model::{Device, Project};
    use crate::session::Selection;

    fn put(dir: &std::path::Path, name: &str) -> MediaRef {
        let path = dir.join(name);
        std::fs::write(&path, format!("what is in {name}")).unwrap();
        let mut media = MediaRef::default();
        media.set_path(path);
        media
    }

    /// A project with a Sampler on its first track.
    fn project(sampler: Sampler) -> Project {
        let mut project = Project::empty();
        let (track, id) = (project.add_track("Keys"), project.new_id());
        let device = Device { sampler: Some(sampler), ..Device::create("Sampler", id).unwrap() };
        project.track_mut(track).unwrap().insert_device(device);
        project
    }

    fn sampler(project: &mut Project) -> &mut Sampler {
        project.tracks[0].devices[0].sampler.as_mut().unwrap()
    }

    #[test]
    fn zones_and_slices_travel_with_the_project_and_their_files_with_them() {
        let dir = std::env::temp_dir().join(format!("mms-zones-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut full = Zone {
            root: 61,
            tune: -12.5,
            track: 50.0,
            keys: [40, 70],
            key_fade: [3, 4],
            velocities: [20, 99],
            velocity_fade: [5, 6],
            gain: -3.25,
            pan: 40.0,
            start: 0.125,
            end: Some(1.5),
            looping: LoopMode::PingPong,
            loop_start: 0.5,
            loop_end: Some(1.25),
            loop_fade: 0.0625,
            robin: 2,
            choke: 3,
            play: Play::Release,
            ..Zone::of(put(&dir, "Low Keys C3.wav"))
        };
        let mut before = Sampler::default();
        before.add([full.clone(), Zone::of(put(&dir, "Plain.wav"))]);
        before.slicing = Slicing { media: Some(put(&dir, "Beat.wav")), cuts: Cuts::Hand, sensitivity: 0.25, parts: 7, hand: vec![0.25, 1.0 / 3.0], first: 40, whole: true };
        before.slices = true;
        let bytes = to_bytes(&project(before.clone()), &Selection::default(), None).unwrap();
        for file in ["Low Keys C3.wav", "Plain.wav", "Beat.wav"] {
            // Its files are read out of the project where they aren't on this computer any more.
            let id = crate::media_store::id_for(&dir.join(file));
            std::fs::remove_file(dir.join(file)).unwrap();
            crate::media_store::adopt(&id, &dir.join("elsewhere").join(&id));
        }
        let mut loaded = from_bytes(&bytes).unwrap().project;
        let after = sampler(&mut loaded);
        let names: Vec<String> = after.zones.iter().map(Zone::name).collect();
        assert_eq!(names, ["Low Keys C3", "Plain"]);
        for (media, file) in after.zones.iter().map(|z| &z.media).chain([&after.slicing.media]).zip(["Low Keys C3.wav", "Plain.wav", "Beat.wav"]) {
            let path = media.as_ref().and_then(|m| m.path.clone()).unwrap();
            assert_eq!(std::fs::read_to_string(path).unwrap(), format!("what is in {file}"));
        }
        // But for where the files are now, all of it is as it was.
        full.media = after.zones[0].media.clone();
        full.id = before.zones[0].id;
        assert_eq!(after.zones[0], full);
        after.slicing.media = before.slicing.media.clone();
        assert_eq!((after.slicing.clone(), after.slices), (before.slicing, true));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_setting_is_set_as_a_file_has_it_and_back_to_a_new_zones() {
        let mut zone = Zone { id: 4, ..Zone::default() };
        for (name, value) in [("keys", "50 60"), ("gain", "-6"), ("loop", "until-release"), ("end", "2.5"), ("play", "whole")] {
            set(&mut zone, name, Some(value)).unwrap();
        }
        assert_eq!((zone.id, zone.keys, zone.gain, zone.looping, zone.end, zone.play), (4, [50, 60], -6.0, LoopMode::UntilRelease, Some(2.5), Play::Whole));
        for name in ["keys", "gain", "loop", "end", "play"] {
            set(&mut zone, name, None).unwrap();
        }
        assert_eq!(zone, Zone { id: 4, ..Zone::default() });
        for (name, value) in [("wobble", "1"), ("loop", "sideways"), ("gain", "loud"), ("id", "9")] {
            assert!(set(&mut zone, name, Some(value)).is_err(), "{name}={value}");
        }
    }

    #[test]
    fn each_change_to_the_zones_is_a_step_with_a_name_to_take_back() {
        let mut project = project(Sampler::default());
        let mut selection = Selection::default();
        let mut history = History::start(&project, &selection, "Start");
        let mut steps = Vec::new();
        let mut step = |project: &mut Project, change: &dyn Fn(&mut Sampler)| {
            change(sampler(project));
            history.commit(project, &selection, false, None);
            steps.push((history.entries().last().unwrap().label.clone(), sampler(project).clone()));
        };
        step(&mut project, &|s| {
            s.add([Zone::default(), Zone::default()]);
        });
        step(&mut project, &|s| s.zones[0].keys = [10, 20]);
        step(&mut project, &|s| s.zones[1].gain = -3.0);
        step(&mut project, &|s| s.slices = true);
        step(&mut project, &|s| s.slicing.parts = 5);
        step(&mut project, &|s| {
            s.zones.remove(0);
        });
        let labels: Vec<&str> = steps.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(labels, ["Add 2 Zones", "Move Zone", "Edit Zone", "Play Slices", "Edit Slices", "Delete Zone"]);
        for (label, was) in steps.iter().rev() {
            assert_eq!(sampler(&mut project), was, "after {label}");
            history.undo(&mut project, &mut selection);
        }
        assert_eq!(sampler(&mut project), &Sampler::default());
    }

    #[test]
    fn two_people_at_the_zones_at_once_both_get_theirs() {
        let mut both = Sampler::default();
        both.add([Zone::default(), Zone::default()]);
        let start = document(&project(both), &Selection::default(), false);
        let by = |seat: u64, edit: &dyn Fn(&mut Sampler)| {
            crate::model::ids::take_seat(Some(seat));
            let mut p = read_document(&start).unwrap().0;
            edit(sampler(&mut p));
            crate::model::ids::take_seat(None);
            crate::changes::diff(start.clone(), &document(&p, &Selection::default(), false), |_, _| false)
        };
        let one = by(1, &|s| {
            s.zones[0].keys = [0, 59];
            s.add([Zone { root: 30, ..Zone::default() }]);
        });
        let other = by(2, &|s| {
            s.zones[0].gain = -6.0;
            s.zones[1].keys = [60, 127];
            s.add([Zone { root: 90, ..Zone::default() }]);
        });
        let mut now = start.clone();
        crate::changes::apply(&mut now, &one);
        crate::changes::apply(&mut now, &other);
        let mut merged = read_document(&now).unwrap().0;
        let zones = &sampler(&mut merged).zones;
        assert_eq!((zones[0].keys, zones[0].gain, zones[1].keys), ([0, 59], -6.0, [60, 127]));
        let mut roots: Vec<u8> = zones[2..].iter().map(|z| z.root).collect();
        roots.sort();
        assert_eq!(roots, [30, 90]);
        assert_ne!(zones[2].id, zones[3].id);
    }
}
