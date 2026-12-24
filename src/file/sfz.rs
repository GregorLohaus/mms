//! Instruments in the SFZ format, a text naming samples and the notes that play them, read into a
//! Sampler's zones and settings. What a Sampler has nothing for is left out, and said to be: a zone
//! has its own keys, velocities, tuning, loop, round robin and choke group, where the envelopes and
//! the filter are the whole Sampler's, set to what most of the instrument asks for.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::audio_file::{Description, describe};
use crate::model::sampler::{self as s, GROUPS, LoopMode, Play, Zone, give_ids};
use crate::model::{MediaRef, filter};

/// An instrument read: what a Sampler takes of it.
#[derive(Debug, Default)]
pub struct Instrument {
    pub zones: Vec<Zone>,
    /// The Sampler's parameters it sets, by index, in their own units.
    pub params: Vec<(usize, f32)>,
    /// What was left out of it, a sentence's part each.
    pub left_out: Vec<String>,
}

/// How deep files include one another: further, they go round.
const DEEPEST: usize = 16;
/// How many names a sentence lists before it only counts the rest.
const LISTED: usize = 10;

/// The text of the file at `path` with what it includes in its place, its comments and definitions
/// taken out and what is defined put in.
fn whole_text(path: &Path, folder: &Path, defined: &mut Vec<(String, String)>, depth: usize, out: &mut String) -> Result<(), String> {
    if depth > DEEPEST {
        return Err(format!("{} includes itself", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let mut comment = false;
    for line in text.lines() {
        let line = uncommented(line, &mut comment);
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("#define") {
            let mut words = rest.split_whitespace();
            if let (Some(name), Some(value)) = (words.next().filter(|n| n.starts_with('$')), words.next()) {
                let value = filled_in(value, defined);
                defined.retain(|(n, _)| n != name);
                defined.push((name.to_string(), value));
                // The longest first, so $KEYS isn't taken for $KEY and an S.
                defined.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
            }
        } else if let Some(rest) = trimmed.strip_prefix("#include") {
            let name = filled_in(rest, defined);
            let name = name.trim().trim_matches('"');
            whole_text(&found(folder, name), folder, defined, depth + 1, out)?;
        } else {
            out.push_str(&filled_in(&line, defined));
            out.push('\n');
        }
    }
    Ok(())
}

/// `line` without what is commented out of it; `inside` says whether a longer comment is open.
fn uncommented(line: &str, inside: &mut bool) -> String {
    let mut out = String::new();
    let mut rest = line;
    loop {
        if *inside {
            let Some(end) = rest.find("*/") else { return out };
            (rest, *inside) = (&rest[end + 2..], false);
        }
        match (rest.find("//"), rest.find("/*")) {
            (Some(all), some) if some.is_none_or(|s| all < s) => return out + &rest[..all],
            (_, Some(start)) => {
                out.push_str(&rest[..start]);
                (rest, *inside) = (&rest[start + 2..], true);
            }
            _ => return out + rest,
        }
    }
}

fn filled_in(text: &str, defined: &[(String, String)]) -> String {
    let mut text = text.to_string();
    if text.contains('$') {
        for (name, value) in defined {
            text = text.replace(name.as_str(), value);
        }
    }
    text
}

/// The file `name` says, from `folder`: with either slash, and in capitals or not where only one of
/// them is there (written where that makes no difference, read where it does).
fn found(folder: &Path, name: &str) -> PathBuf {
    let name = name.replace('\\', "/");
    let path = folder.join(&name);
    if path.exists() {
        return path;
    }
    let mut at = folder.to_path_buf();
    for part in name.split('/').filter(|p| !p.is_empty() && *p != ".") {
        let next = at.join(part);
        let as_there = || std::fs::read_dir(&at).ok()?.flatten().map(|e| e.file_name()).find(|n| n.to_string_lossy().eq_ignore_ascii_case(part));
        at = if part == ".." || next.exists() { next } else { as_there().map_or(next, |n| at.join(n)) };
    }
    at
}

type Opcodes = HashMap<String, String>;

/// Where a header or an opcode starts in `text`, from `from` on.
fn next_mark(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let named = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    (from..bytes.len()).find(|&i| match bytes[i] {
        b'<' => true,
        b if named(b) && (i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'>') => bytes[i..].iter().position(|b| !named(*b)).is_some_and(|n| bytes[i + n] == b'='),
        _ => false,
    })
}

/// Goes through the headers of `text`, giving each with its own opcodes in the order they come.
fn headers(text: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut headers: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for line in text.lines() {
        let mut at = next_mark(line, 0);
        while let Some(start) = at {
            if line[start..].starts_with('<') {
                let end = line[start..].find('>').map_or(line.len(), |n| start + n);
                headers.push((line[start + 1..end].trim().to_lowercase(), Vec::new()));
                at = next_mark(line, (end + 1).min(line.len()));
                continue;
            }
            let equals = start + line[start..].find('=').unwrap_or(0);
            // A value goes on to the next opcode: a sample's name has spaces in it.
            let next = next_mark(line, equals + 1);
            if let Some((_, opcodes)) = headers.last_mut() {
                opcodes.push((line[start..equals].to_lowercase(), line[equals + 1..next.unwrap_or(line.len())].trim().to_string()));
            }
            at = next;
        }
    }
    headers
}

/// A key by its number or its name, C4 being middle C here.
fn key(text: &str) -> Option<i32> {
    if let Ok(n) = text.parse::<i32>() {
        return Some(n);
    }
    let at = text.find(|c: char| c.is_ascii_digit() || c == '-')?;
    let octave: i32 = text[at..].parse().ok()?;
    let within = crate::model::pattern::parse_note(&format!("{}3", &text[..at]))? as i32 - 60;
    Some((octave + 1) * 12 + within)
}

/// The value given most often, and whether others were.
fn most<T: PartialEq + Copy>(values: &[T]) -> Option<(T, bool)> {
    let mut counts: Vec<(T, usize)> = Vec::new();
    for v in values {
        match counts.iter_mut().find(|(c, _)| c == v) {
            Some((_, n)) => *n += 1,
            None => counts.push((*v, 1)),
        }
    }
    let first = counts.iter().map(|(_, n)| *n).max()?;
    counts.iter().find(|(_, n)| *n == first).map(|(v, _)| (*v, counts.len() > 1))
}

/// Opcodes that say nothing of how it sounds, or that are taken account of without being a zone's.
fn quiet(name: &str) -> bool {
    const NAMES: [&str; 12] = ["sample", "default_path", "key", "note_offset", "octave_offset", "sw_label", "sw_default", "sw_lokey", "sw_hikey", "sw_last", "polyphony", "hint_ram_based"];
    NAMES.contains(&name) || name.ends_with("_label") || ["label_", "hint_", "set_cc", "locc", "hicc", "on_locc", "on_hicc", "image"].iter().any(|start| name.starts_with(start))
}

/// The parameters of a Sampler that opcodes set for all its zones: which, and how a value becomes one.
type Setting = (&'static str, usize, fn(f64) -> f64);
const SETTINGS: [Setting; 18] = [
    ("ampeg_attack", s::ATTACK, |v| v * 1000.0),
    ("ampeg_hold", s::HOLD, |v| v * 1000.0),
    ("ampeg_decay", s::DECAY, |v| v * 1000.0),
    ("ampeg_sustain", s::SUSTAIN, |v| v),
    ("ampeg_release", s::RELEASE, |v| v * 1000.0),
    ("amp_veltrack", s::VELOCITY, |v| v),
    ("cutoff", s::CUTOFF, |v| v),
    // In dB, up to the most a stage has here.
    ("resonance", s::RESONANCE, |v| v / 24.0 * 100.0),
    // In cents a key, cents over the velocities, and cents.
    ("fil_keytrack", s::KEY_TRACK, |v| v),
    ("fil_veltrack", s::FILTER_VELOCITY, |v| v / 4800.0 * 100.0),
    ("fileg_depth", s::FILTER_ENV, |v| v / 7200.0 * 100.0),
    ("fileg_attack", s::F_ATTACK, |v| v * 1000.0),
    ("fileg_hold", s::F_HOLD, |v| v * 1000.0),
    ("fileg_decay", s::F_DECAY, |v| v * 1000.0),
    ("fileg_sustain", s::F_SUSTAIN, |v| v),
    ("fileg_release", s::F_RELEASE, |v| v * 1000.0),
    ("bend_smooth", usize::MAX, |v| v),
    ("fil_type", s::FILTER, |v| v),
];

/// The kind of filter an SFZ calls `name`.
fn filter_kind(name: &str) -> Option<usize> {
    Some(match name {
        "lpf_1p" | "lpf_2p" | "lpf_2p_sv" | "lsh" => filter::LOW_PASS,
        "hpf_1p" | "hpf_2p" | "hpf_2p_sv" => filter::HIGH_PASS,
        "bpf_1p" | "bpf_2p" | "bpf_2p_sv" => filter::BAND_PASS,
        "lpf_4p" | "lpf_6p" => filter::STEEP + filter::LOW_PASS,
        "hpf_4p" | "hpf_6p" => filter::STEEP + filter::HIGH_PASS,
        "bpf_4p" | "bpf_6p" => filter::STEEP + filter::BAND_PASS,
        "comb" => filter::COMB,
        _ => return None,
    })
}

/// What takes a region's turn: where it is among those that share its notes, one of so many or a part
/// of what chance decides.
fn turn(of: &Opcodes) -> Option<u32> {
    let number = |name: &str| of.get(name).and_then(|v| v.parse::<f64>().ok());
    if number("seq_length").is_some_and(|n| n > 1.0) {
        return Some(number("seq_position").unwrap_or(1.0) as u32);
    }
    let (low, high) = (number("lorand").unwrap_or(0.0), number("hirand").unwrap_or(1.0));
    (low > 0.0 || high < 1.0).then_some((low * 10000.0) as u32)
}

/// How a zone's edge and its fade are said here: `[low, high]` of one going in from `from` (silent
/// there) to `to`, on the side `rising` says.
fn fade(edges: &mut [u8; 2], fades: &mut [u8; 2], from: Option<i32>, to: Option<i32>, rising: bool) {
    let (Some(from), Some(to)) = (from, to) else { return };
    if rising {
        edges[0] = edges[0].max((from + 1).clamp(0, 127) as u8);
        fades[0] = (to - edges[0] as i32).clamp(0, 127) as u8;
    } else {
        edges[1] = edges[1].min((to - 1).clamp(0, 127) as u8);
        fades[1] = (edges[1] as i32 - from).clamp(0, 127) as u8;
    }
}

fn named(names: impl IntoIterator<Item = String>) -> String {
    let names: Vec<String> = names.into_iter().collect();
    let more = names.len().saturating_sub(LISTED);
    let listed = names[..names.len() - more].join(", ");
    if more > 0 { format!("{listed} and {more} more") } else { listed }
}

pub fn read(path: &Path) -> Result<Instrument, String> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let mut text = String::new();
    whole_text(path, folder, &mut Vec::new(), 0, &mut text)?;
    let headers = headers(&text);
    let mut out = Instrument::default();

    // Each region with all that holds for it, from the widest header down.
    let mut control = Opcodes::new();
    let mut levels: [Opcodes; 3] = Default::default();
    let mut regions: Vec<Opcodes> = Vec::new();
    for (header, opcodes) in &headers {
        let into = |to: &mut Opcodes| {
            for (name, value) in opcodes {
                if name == "key" {
                    for name in ["lokey", "hikey", "pitch_keycenter"] {
                        to.insert(name.into(), value.clone());
                    }
                }
                to.insert(name.clone(), value.clone());
            }
        };
        match header.as_str() {
            "control" => into(&mut control),
            "global" | "master" | "group" => {
                let level = ["global", "master", "group"].iter().position(|h| h == header).unwrap_or(0);
                levels[level..].iter_mut().for_each(Opcodes::clear);
                into(&mut levels[level]);
            }
            "region" => {
                let mut region = Opcodes::new();
                for level in &levels {
                    region.extend(level.iter().map(|(k, v)| (k.clone(), v.clone())));
                }
                into(&mut region);
                if let Some(path) = control.get("default_path") {
                    region.insert("default_path".into(), path.clone());
                }
                regions.push(region);
            }
            _ => {}
        }
    }
    if regions.is_empty() {
        return Err(format!("{}: no <region> in it", path.display()));
    }

    let number_in = |of: &Opcodes, name: &str| of.get(name).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
    let key_shift = number_in(&control, "note_offset").unwrap_or(0.0) as i32 + 12 * number_in(&control, "octave_offset").unwrap_or(0.0) as i32;
    // What a key switches to: only one of them can be played here.
    let switches: std::collections::BTreeSet<i32> = regions.iter().filter_map(|r| key(r.get("sw_last")?)).collect();
    let switched = regions.iter().find_map(|r| key(r.get("sw_default")?)).filter(|k| switches.contains(k)).or_else(|| switches.first().copied());
    if let Some(on) = switched.filter(|_| switches.len() > 1) {
        let label = regions.iter().find(|r| r.get("sw_last").and_then(|k| key(k)) == Some(on)).and_then(|r| r.get("sw_label"));
        out.left_out.push(format!("{} of its key switches (it plays {})", switches.len() - 1, label.cloned().unwrap_or_else(|| format!("what key {on} switches to"))));
    }
    let controllers: HashMap<u32, f64> = control.iter().filter_map(|(k, v)| Some((k.strip_prefix("set_cc")?.parse().ok()?, v.parse().ok()?))).collect();
    // Whether the controllers where they start let a region sound.
    let lets = |region: &Opcodes| {
        region.iter().all(|(name, value)| {
            let (cc, low) = match (name.strip_prefix("locc"), name.strip_prefix("hicc")) {
                (Some(cc), _) => (cc, true),
                (_, Some(cc)) => (cc, false),
                _ => return true,
            };
            let (Ok(cc), Ok(edge)) = (cc.parse::<u32>(), value.parse::<f64>()) else { return true };
            let at = controllers.get(&cc).copied().unwrap_or(match cc {
                7 => 100.0,
                10 => 64.0,
                11 => 127.0,
                _ => 0.0,
            });
            if low { at >= edge } else { at <= edge }
        })
    };

    let mut unknown: BTreeMap<String, usize> = BTreeMap::new();
    let mut missing: std::collections::BTreeSet<String> = Default::default();
    let (mut conditional, mut made_up) = (0, 0);
    let mut said: HashMap<PathBuf, Option<Description>> = HashMap::new();
    // Off groups are numbers of any size: here they count up from 1.
    let cut: std::collections::BTreeSet<&String> = regions.iter().filter_map(|r| r.get("off_by")).collect();
    let choke = |of: &Opcodes| {
        let group = of.get("off_by").or_else(|| of.get("group").filter(|g| cut.contains(g)))?;
        cut.iter().position(|g| *g == group).map(|n| (n as u8).saturating_add(1).min(GROUPS))
    };
    let mut takes: Vec<(u32, Zone)> = Vec::new();
    let mut turns: HashMap<([u8; 2], [u8; 2], Play, u32), u8> = HashMap::new();
    let mut settings: Vec<Vec<f64>> = vec![Vec::new(); SETTINGS.len()];
    let mut vary: Vec<&str> = Vec::new();
    for region in &regions {
        if region.get("sw_last").and_then(|k| key(k)).is_some_and(|k| Some(k) != switched) {
            continue;
        }
        let number = |name: &str| number_in(region, name);
        let on_key = |name: &str| region.get(name).and_then(|v| key(v)).map(|k| if k < 0 { k } else { k + key_shift });
        let trigger = region.get("trigger").map_or("attack", String::as_str);
        if !lets(region) || region.keys().any(|k| k.starts_with("on_locc") || k.starts_with("on_hicc") || k.starts_with("sw_down") || k.starts_with("sw_previous")) || trigger == "legato" || on_key("hikey").is_some_and(|k| k < 0) || number("end") == Some(-1.0) {
            conditional += 1;
            continue;
        }
        let Some(name) = region.get("sample").filter(|n| !n.is_empty()) else { continue };
        if name.starts_with('*') {
            made_up += (name != "*silence") as usize;
            continue;
        }
        let file = found(folder, &format!("{}{name}", region.get("default_path").map_or("", String::as_str)));
        let says = said.entry(file.clone()).or_insert_with(|| if file.is_file() { Some(describe(&file).unwrap_or_default()) } else { None });
        let Some(says) = *says else {
            missing.insert(name.clone());
            continue;
        };
        let seconds = |frames: f64| frames.max(0.0) / if says.rate > 0 { says.rate as f64 } else { 44100.0 };
        let mut zone = Zone { media: Some(MediaRef { path: Some(file), ..MediaRef::default() }), ..Zone::default() };

        // Its keys and velocities, and where it plays at its own pitch.
        let edge = |v: Option<i32>, or: u8| v.map_or(or, |v| v.clamp(0, 127) as u8);
        zone.keys = [edge(on_key("lokey"), 0), edge(on_key("hikey"), 127)];
        zone.velocities = [edge(number("lovel").map(|v| v as i32), 1).max(1), edge(number("hivel").map(|v| v as i32), 127)];
        fade(&mut zone.keys, &mut zone.key_fade, on_key("xfin_lokey"), on_key("xfin_hikey"), true);
        fade(&mut zone.keys, &mut zone.key_fade, on_key("xfout_lokey"), on_key("xfout_hikey"), false);
        let velocity = |name: &str| number(name).map(|v| v as i32);
        fade(&mut zone.velocities, &mut zone.velocity_fade, velocity("xfin_lovel"), velocity("xfin_hivel"), true);
        fade(&mut zone.velocities, &mut zone.velocity_fade, velocity("xfout_lovel"), velocity("xfout_hivel"), false);
        if zone.keys[0] > zone.keys[1] || zone.velocities[0] > zone.velocities[1] {
            continue;
        }
        let center = match region.get("pitch_keycenter").map(String::as_str) {
            Some("sample") => says.root.map(|(key, _)| key as i32),
            Some(_) => on_key("pitch_keycenter"),
            None => None,
        };
        let root = center.unwrap_or(60 + key_shift) - number("transpose").unwrap_or(0.0) as i32;
        zone.root = root.clamp(0, 127) as u8;
        zone.tune = number("tune").or_else(|| number("pitch")).unwrap_or(0.0) as f32 + (zone.root as i32 - root) as f32 * 100.0;
        zone.track = number("pitch_keytrack").unwrap_or(100.0) as f32;

        let volume: f64 = ["volume", "group_volume", "master_volume", "global_volume"].iter().filter_map(|n| number(n)).sum();
        zone.gain = (volume + number("amplitude").map_or(0.0, |a| 20.0 * (a.max(0.01) / 100.0).log10())) as f32;
        zone.pan = number("pan").unwrap_or(0.0) as f32;

        zone.start = seconds(number("offset").unwrap_or(0.0));
        // Ends are the last frame played.
        zone.end = number("end").filter(|e| *e > 0.0).map(|e| seconds(e + 1.0));
        let mode = region.get("loop_mode").or_else(|| region.get("loopmode")).map(String::as_str);
        zone.play = match (trigger, mode) {
            ("release" | "release_key", _) => Play::Release,
            (_, Some("one_shot")) => Play::Whole,
            _ => Play::Held,
        };
        zone.looping = match mode {
            Some("loop_continuous") => LoopMode::Forward,
            Some("loop_sustain") => LoopMode::UntilRelease,
            // Without a word on it, a sample that has a loop in it loops.
            None if says.looped.is_some() => LoopMode::Forward,
            _ => LoopMode::Off,
        };
        if zone.looping != LoopMode::Off {
            let point = |names: [&str; 2]| names.iter().find_map(|n| number(n));
            let (start, end) = (point(["loop_start", "loopstart"]), point(["loop_end", "loopend"]));
            zone.loop_start = seconds(start.or(says.looped.map(|l| l.0 as f64)).unwrap_or(0.0));
            zone.loop_end = end.map(|e| e + 1.0).or(says.looped.map(|l| l.1 as f64)).map(seconds);
            zone.loop_fade = number("loop_crossfade").unwrap_or(0.0);
            let alternates = match region.get("loop_type") {
                Some(kind) => kind == "alternate",
                None => says.looped.is_some_and(|l| l.2),
            };
            if alternates && zone.looping == LoopMode::Forward {
                zone.looping = LoopMode::PingPong;
            }
        }
        zone.choke = choke(region).unwrap_or(0);
        zone.tidy();
        // Those that share their notes and take turns are a group, but for two that take the same
        // turn: they sound together, so the second is of another group that turns along.
        let at = turn(region);
        if let Some(at) = at {
            let together = turns.entry((zone.keys, zone.velocities, zone.play, at)).or_insert(0);
            *together = together.saturating_add(1).min(GROUPS);
            zone.robin = *together;
        }

        // The whole Sampler's settings, by what the notes ask for: how a key falls back is no matter.
        if zone.play != Play::Release {
            for ((name, _, from), given) in SETTINGS.iter().zip(&mut settings) {
                let value = match *name {
                    "fil_type" => region.get(*name).map(|kind| filter_kind(kind).unwrap_or(filter::LOW_PASS) as f64),
                    _ => number(name),
                };
                given.extend(value.map(from));
            }
        }
        const ZONES: [&str; 41] = [
            "lokey", "hikey", "pitch_keycenter", "lovel", "hivel", "xfin_lokey", "xfin_hikey", "xfout_lokey", "xfout_hikey", "xfin_lovel", "xfin_hivel", "xfout_lovel", "xfout_hivel", "tune", "pitch", "transpose", "pitch_keytrack", "volume", "group_volume", "master_volume",
            "global_volume", "amplitude", "pan", "offset", "end", "loop_mode", "loopmode", "loop_start", "loopstart", "loop_end", "loopend", "loop_crossfade", "loop_type", "trigger", "group", "off_by", "seq_length", "seq_position", "lorand", "hirand", "sample",
        ];
        for name in region.keys().filter(|n| !ZONES.contains(&n.as_str()) && !quiet(n) && !SETTINGS.iter().any(|(s, ..)| s == n)) {
            *unknown.entry(name.clone()).or_insert(0) += 1;
        }
        takes.push((at.unwrap_or(0), zone));
    }

    // In the order of their turns, which is that in which a group's zones take them.
    takes.sort_by_key(|(at, _)| *at);
    out.zones = takes.into_iter().map(|(_, zone)| zone).collect();
    give_ids(&mut out.zones);

    for ((name, param, _), given) in SETTINGS.iter().zip(&settings) {
        let Some((value, varies)) = most(given).filter(|_| *param != usize::MAX) else { continue };
        out.params.push((*param, value as f32));
        if varies || given.len() < out.zones.iter().filter(|z| z.play != Play::Release).count() && *name == "cutoff" {
            vary.push(name);
        }
    }
    let mut unless_set = |param: usize, value: f32| {
        if !out.params.iter().any(|(p, _)| *p == param) {
            out.params.push((param, value));
        }
    };
    if settings[6].is_empty() {
        unless_set(s::FILTER_ON, 0.0);
    } else {
        unless_set(s::FILTER_ON, 1.0);
        unless_set(s::FILTER, filter::LOW_PASS as f32);
    }
    // An SFZ's loudness goes by the square of the velocity.
    unless_set(s::VELOCITY_CURVE, 50.0);
    unless_set(s::VELOCITY, 100.0);

    if !missing.is_empty() {
        out.left_out.push(format!("{} that weren't found ({})", if missing.len() == 1 { "a sample".into() } else { format!("{} samples", missing.len()) }, named(missing)));
    }
    if conditional > 0 {
        out.left_out.push(format!("{conditional} regions that only a pedal, a controller or a slur plays"));
    }
    if made_up > 0 {
        out.left_out.push(format!("{made_up} regions with a generated wave"));
    }
    if !vary.is_empty() {
        out.left_out.push(format!("other values than the most common of {}, which all its zones share", vary.join(", ")));
    }
    if !unknown.is_empty() {
        out.left_out.push(format!("the opcodes {}", named(unknown.into_keys())));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with `files`, those that end in .wav short silent ones at 48 kHz.
    fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mms-sfz-{name}-{}", std::process::id()));
        for (file, text) in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            if file.ends_with(".wav") {
                crate::audio_data::write_wav(&path, 48000, &[0.0; 4800], &[0.0; 4800]).unwrap();
            } else {
                std::fs::write(path, text).unwrap();
            }
        }
        dir
    }

    fn of<'a>(instrument: &'a Instrument, name: &str) -> &'a Zone {
        instrument.zones.iter().find(|z| z.name() == name).unwrap_or_else(|| panic!("no {name}"))
    }

    fn param(instrument: &Instrument, param: usize) -> Option<f32> {
        instrument.params.iter().find(|(p, _)| *p == param).map(|(_, v)| *v)
    }

    #[test]
    fn regions_take_what_is_said_above_them() {
        let dir = folder("levels", &[("Samples/Piano C4.wav", ""), ("Samples/Piano F#4 soft.wav", ""), ("Samples/up.wav", ""), ("piano.sfz", "\
// A piano
<control> default_path=samples\\
#define $LOUD 91
<global> ampeg_release=0.4 volume=-3 /* all
of it */ amp_veltrack=80
<master> pan=20
<group> lokey=c4 hikey=e4 pitch_keycenter=c4
<region> sample=Piano C4.wav lovel=$LOUD
<region> sample=Piano C4.wav hivel=90 volume=-9 tune=-12 offset=480 end=2399
<group> key=66 <region> sample=Piano F#4 soft.wav transpose=2
<global> <region> sample=up.wav trigger=release key=61
")]);
        let read = read(&dir.join("piano.sfz")).unwrap();
        assert_eq!(read.left_out, Vec::<String>::new());
        assert_eq!(read.zones.len(), 4);
        let hard = &read.zones[0];
        assert_eq!((hard.keys, hard.root, hard.velocities, hard.gain, hard.pan), ([60, 64], 60, [91, 127], -3.0, 20.0));
        let soft = &read.zones[1];
        assert_eq!((soft.velocities, soft.gain, soft.tune, soft.start, soft.end), ([1, 90], -9.0, -12.0, 0.01, Some(0.05)));
        let sharp = of(&read, "Piano F#4 soft");
        assert_eq!((sharp.keys, sharp.root), ([66, 66], 64), "two semitones up is a root two down");
        assert_eq!((of(&read, "up").play, of(&read, "up").gain, of(&read, "up").pan), (Play::Release, 0.0, 0.0), "a new global clears the levels under it");
        assert_eq!((param(&read, s::RELEASE), param(&read, s::VELOCITY), param(&read, s::FILTER_ON)), (Some(400.0), Some(80.0), Some(0.0)));
    }

    #[test]
    fn what_takes_turns_loops_and_chokes_comes_with_it() {
        let dir = folder("turns", &[("a.wav", ""), ("b.wav", ""), ("open.wav", ""), ("closed.wav", ""), ("pad.wav", ""), ("more/hats.sfz", "\
<group> key=46 group=1 off_by=2 loop_mode=one_shot <region> sample=open.wav
<group> key=42 group=2 <region> sample=closed.wav loop_mode=one_shot"), ("kit.sfz", "\
<group> key=38 seq_length=2
<region> seq_position=2 sample=b.wav
<region> seq_position=1 sample=a.wav
<region> seq_position=1 sample=pad.wav
<group> key=39 <region> hirand=0.5 sample=a.wav <region> lorand=0.5 sample=b.wav
#include \"more/hats.sfz\"
<group> lokey=48 hikey=72 xfout_lokey=68 xfout_hikey=73 loop_mode=loop_sustain loop_start=480 loop_end=959 loop_crossfade=0.005
<region> sample=pad.wav")]);
        let read = read(&dir.join("kit.sfz")).unwrap();
        assert_eq!(read.left_out, Vec::<String>::new());
        let snares: Vec<(String, u8)> = read.zones.iter().filter(|z| z.keys == [38, 38]).map(|z| (z.name(), z.robin)).collect();
        assert_eq!(snares, [("a".into(), 1), ("pad".into(), 2), ("b".into(), 1)], "in turn, and those of one turn together");
        assert!(read.zones.iter().filter(|z| z.keys == [39, 39]).all(|z| z.robin == 1));
        let (open, closed) = (of(&read, "open"), of(&read, "closed"));
        assert!(open.choke > 0 && open.choke == closed.choke && open.play == Play::Whole);
        let pad = read.zones.iter().find(|z| z.keys[0] == 48).unwrap();
        assert_eq!((pad.keys, pad.key_fade), ([48, 72], [0, 4]));
        assert_eq!((pad.looping, pad.loop_start, pad.loop_end, pad.loop_fade), (LoopMode::UntilRelease, 0.01, Some(0.02), 0.005));
    }

    #[test]
    fn what_is_left_out_is_said() {
        let dir = folder("left", &[("a.wav", ""), ("odd.sfz", "\
<region> sample=a.wav eq1_gain=3 cutoff=800 fil_type=lpf_4p key=60
<region> sample=a.wav cutoff=1200 key=61
<region> sample=a.wav cutoff=800 key=62
<region> sample=gone.wav
<region> sample=*sine
<region> sample=a.wav locc64=64
<region> sample=a.wav sw_last=24 sw_default=24 sw_label=Bow
<region> sample=a.wav sw_last=25 sw_label=Pluck")]);
        let read = read(&dir.join("odd.sfz")).unwrap();
        assert_eq!(read.zones.len(), 4);
        assert_eq!((param(&read, s::FILTER_ON), param(&read, s::CUTOFF), param(&read, s::FILTER)), (Some(1.0), Some(800.0), Some((filter::STEEP + filter::LOW_PASS) as f32)));
        let said = read.left_out.join("; ");
        for part in ["key switches (it plays Bow)", "gone.wav", "1 regions that only a pedal", "generated wave", "cutoff", "eq1_gain"] {
            assert!(said.contains(part), "{part}: {said}");
        }
        assert!(super::read(&dir.join("none.sfz")).is_err());
    }

    #[test]
    fn keys_go_by_middle_c_as_c4() {
        assert_eq!(["c4", "C4", "a#3", "bb3", "c-1", "g9", "60"].map(key), [Some(60), Some(60), Some(58), Some(58), Some(0), Some(127), Some(60)]);
        assert_eq!(key("x"), None);
    }
}
