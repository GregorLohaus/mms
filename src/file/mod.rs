pub mod preset;
pub mod sampler;
pub mod sfz;
pub mod xml;

use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use eframe::egui::Color32;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::model::kick;
use crate::model::shaper;
use crate::model::drum_machine::{DrumPattern, LINE, PADS, PATTERNS, Source};
use crate::model::{
    AutomationLane, AutomationPoint, AutomationShape, Clip, ClipContent, ClipKind, Cycle, Device, DeviceKind, MIN_LAUNCHER_ROWS, MediaRef, Note,
    Param, ParamTarget, Pattern, Row, PluginFormat, PluginRef, Project, Settings, Step, Track, Tuning, Uid,
};
use crate::history::{self, History};
use crate::session::{Selection, TimeSelection};
use xml::Element;

pub const EXTENSION: &str = "mmsp";
const MIMETYPE: &str = "application/x-mms-project";
const VERSION: u32 = 1;

fn color_hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

fn parse_color(s: &str) -> Result<Color32, String> {
    let hex = s.strip_prefix('#').unwrap_or(s);
    let v = u32::from_str_radix(hex, 16).map_err(|_| format!("Invalid color {s}"))?;
    if hex.len() != 6 {
        return Err(format!("Invalid color {s}"));
    }
    Ok(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// A parameter of the track's, as an element `name`: plugin parameters by their id, built-in
/// ones by their name, so they are found again if parameters are added or reordered.
fn target_element(name: &str, track: &Track, target: ParamTarget) -> Element {
    match target {
        ParamTarget::Volume => Element::new(name).attr("target", "volume"),
        ParamTarget::Pan => Element::new(name).attr("target", "pan"),
        ParamTarget::Send(to) => Element::new(name).attr("target", "send").attr("to", to.0),
        ParamTarget::Device { device, param } => {
            let found = track
                .devices
                .iter()
                .find(|d| d.id == device)
                .and_then(|d| d.params.get(param).map(|p| (d.plugin.is_some(), p)));
            Element::new(name)
                .attr("target", "device")
                .attr("device", device.0)
                .attr_opt("param", found.map(|(_, p)| p.name.clone()))
                .attr_opt("paramId", found.filter(|(plugin, _)| *plugin).map(|(_, p)| p.id))
        }
    }
}

fn point_element(p: &AutomationPoint) -> Element {
    Element::new("point")
        .attr("beat", p.beat)
        .attr("value", p.value)
        .attr_opt("shape", (p.shape != AutomationShape::Curve).then_some(p.shape.key()))
        .attr_opt("tension", (p.tension != 0.0).then_some(p.tension))
        .attr_opt("handles", (p.shape == AutomationShape::Bezier).then(|| p.handles.iter().flatten().map(|v| v.to_string()).collect::<Vec<_>>().join(" ")))
}

fn read_point(p: &Element) -> Result<AutomationPoint, String> {
    let mut point = AutomationPoint::new(p.parse("beat")?, p.parse("value")?);
    if let Some(shape) = p.get("shape") {
        point.shape = AutomationShape::from_key(shape).ok_or_else(|| format!("Unknown automation shape {shape}"))?;
    }
    point.tension = p.parse_or("tension", 0.0f32)?.clamp(-1.0, 1.0);
    if let Some(handles) = p.get("handles") {
        let v: Vec<f32> = handles.split_whitespace().map(|v| v.parse().map_err(|_| format!("Bad automation handles {handles}"))).collect::<Result<_, _>>()?;
        let [t1, v1, t2, v2] = v[..] else { return Err(format!("Bad automation handles {handles}")) };
        point.handles = [[t1.clamp(0.0, 1.0), v1], [t2.clamp(0.0, 1.0), v2]];
    }
    Ok(point)
}

fn cycle_element(c: &Cycle) -> Element {
    Element::new("cycle").attr("length", c.length).children(c.points.iter().map(point_element))
}

fn read_cycle(el: &Element) -> Result<Cycle, String> {
    let mut points: Vec<AutomationPoint> = el.all("point").map(read_point).collect::<Result<_, _>>()?;
    crate::model::sort_points(&mut points);
    Ok(Cycle { length: el.parse::<f64>("length")?.max(1e-3), points })
}

fn shape_elements(shapes: &[Cycle]) -> impl Iterator<Item = Element> + '_ {
    shaper::Part::ALL.into_iter().zip(shapes).map(|(part, c)| Element::new("shape").attr("of", part.key()).attr("length", c.length).children(c.points.iter().map(point_element)))
}

fn read_shapes(el: &Element) -> Result<Vec<(shaper::Part, Cycle)>, String> {
    el.all("shape").filter_map(|s| shaper::Part::from_key(s.get("of")?).map(|part| Ok((part, read_cycle(s)?)))).collect()
}

fn tuning_element(t: &Tuning) -> Element {
    Element::new("tuning").attr("name", &t.name).attr("cents", t.cents.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" "))
}

/// None for one without degrees.
fn read_tuning(el: &Element) -> Option<Tuning> {
    let cents: Vec<f64> = el.get("cents")?.split_whitespace().filter_map(|c| c.parse().ok()).collect();
    (!cents.is_empty()).then(|| Tuning { name: el.get("name").unwrap_or_default().to_string(), cents })
}

fn pattern_element(p: &Pattern) -> Element {
    Element::new("pattern")
        .attr("length", p.length)
        .children(p.steps.iter().map(|s| {
            Element::new("step")
                .attr("note", s.note)
                .attr("play", s.play.key())
                .attr("accent", s.accent)
                .attr("slide", s.slide)
                .attr_opt("velocity", (s.velocity != 100).then_some(s.velocity))
                .attr_opt("ratchet", (s.ratchet != 1).then_some(s.ratchet))
        }))
}

fn read_pattern(el: &Element) -> Result<Pattern, String> {
    let mut pattern = Pattern { length: 1, steps: [Step::default(); Pattern::MAX] };
    for (slot, s) in pattern.steps.iter_mut().zip(el.all("step")) {
        let play = s.get("play").and_then(crate::model::pattern::Play::from_key).ok_or("a step plays as note, tie or rest")?;
        *slot = Step {
            note: s.parse::<u8>("note")?.min(127),
            play,
            accent: s.parse_or("accent", false)?,
            slide: s.parse_or("slide", false)?,
            velocity: s.parse_or("velocity", 100u8)?.clamp(1, Step::HARDEST),
            ratchet: s.parse_or("ratchet", 1u8)?.clamp(1, Step::MOST_RATCHET),
        };
    }
    pattern.set_length(el.parse("length")?);
    Ok(pattern)
}

fn drum_pattern_element(p: &DrumPattern) -> Element {
    Element::new("drumPattern").attr("note", p.note).attr("length", p.length).children(
        p.steps.iter().enumerate().filter(|(_, row)| row.iter().any(|l| *l > 0)).map(|(pad, row)| Element::new("row").attr("pad", pad).attr("steps", row.iter().map(|l| LINE[*l as usize % 4]).collect::<String>())),
    )
}

fn read_drum_pattern(el: &Element) -> Result<DrumPattern, String> {
    let mut pattern = DrumPattern::new(el.parse::<u8>("note")?.min(127));
    pattern.set_length(el.parse("length")?);
    for row in el.all("row") {
        let pad: usize = row.parse("pad")?;
        if pad < PADS {
            pattern.set_line(pad, row.get("steps").unwrap_or_default());
        }
    }
    Ok(pattern)
}

/// The media an element says is `id`, where it is here: `file`, its name, for one not known here.
pub fn media_ref(id: &str, file: Option<&str>) -> MediaRef {
    // Only a name: a file isn't played from wherever another computer says one is.
    let name = || Path::new(file?).file_name().map(PathBuf::from);
    let path = crate::media_store::resolve(id).or_else(|| crate::media_store::known(id)).or_else(name);
    MediaRef { id: Some(id.to_string()), path, ..Default::default() }
}

/// The parameter a `target_element` names; None when its device or parameter is gone.
fn read_target(l: &Element, track: &Track) -> Result<Option<ParamTarget>, String> {
    Ok(match l.req("target")? {
        "volume" => Some(ParamTarget::Volume),
        "pan" => Some(ParamTarget::Pan),
        "send" => Some(ParamTarget::Send(Uid(l.parse("to")?))),
        "device" => {
            let device = Uid(l.parse("device")?);
            let param_id: Option<u32> = l.get("paramId").and_then(|v| v.parse().ok());
            let name = l.get("param").unwrap_or_default();
            track
                .devices
                .iter()
                .find(|d| d.id == device)
                .and_then(|d| d.params.iter().position(|p| param_id.map_or(p.name == name, |id| p.id == id)))
                .map(|param| ParamTarget::Device { device, param })
        }
        other => return Err(format!("Unknown automation target {other}")),
    })
}

fn state_entry(device: Uid) -> String {
    format!("plugins/{}.state", device.0)
}

/// What a Script has written in it, and what of that plays where that is something else.
fn script_element(s: &crate::model::Script) -> Element {
    Element::new("script").attr("text", &*s.text).attr_opt("plays", (s.plays != s.text).then_some(&*s.plays))
}

fn read_script(el: &Element, language: crate::script::Language) -> Result<crate::model::Script, String> {
    let text: std::sync::Arc<str> = el.req("text")?.into();
    Ok(crate::model::Script { language, plays: el.get("plays").map_or_else(|| text.clone(), |plays| plays.into()), text })
}

fn extra_element(x: &crate::model::Extra) -> Element {
    Element::new("extra")
        .attr("name", &x.name)
        .attr("label", &x.label)
        .attr("mode", &x.mode)
        .attr("text", &x.text)
        .attr("range", format!("{} {}", x.range.0, x.range.1))
        .children(x.curves.iter().map(|c| {
            Element::new("curve")
                .attr("label", &c.label)
                .attr("colour", format!("{} {} {}", c.colour[0], c.colour[1], c.colour[2]))
                .attr("points", c.points.iter().map(|(x, y)| format!("{x}:{y}")).collect::<Vec<_>>().join(" "))
        }))
}

fn device_element(d: &Device, with_state: bool) -> Element {
    let el = Element::new("device")
        .attr("id", d.id.0)
        .attr("type", &d.name)
        .attr("enabled", d.enabled)
        .attr_opt("sidechain", d.sidechain.map(|s| s.key()))
        .attr_opt("branch", d.branch.map(|b| format!("{} {}", b.source.0, b.output)))
        .attr_opt("standsInFor", d.stands_in_for.map(|o| o.0))
        .attr_opt("preset", d.preset.as_deref())
        .attr("folded", d.folded)
        .attr("modulatorsFolded", d.modulators_folded)
        .children(d.inputs.iter().map(|i| {
            Element::new("input")
                .attr("clip", &i.clip)
                .attr("label", &i.label)
                .attr("mask", i.mask)
                .attr("optional", i.optional)
                .attr("main", i.main)
                .attr_opt("track", i.source.map(|s| s.0))
        }))
        .children(d.extras.iter().map(extra_element))
        .children(d.cycle.iter().map(cycle_element))
        .children(shape_elements(&d.shapes))
        .children(d.tuning.iter().map(tuning_element))
        .children(d.kit.iter().map(|kit| {
            let values = |v: &[f32]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ");
            Element::new("kit")
                .children(kit.pads.iter().map(|p| {
                    Element::new("pad")
                        .attr("name", &p.name)
                        .attr("note", p.note)
                        .attr("source", p.source.key())
                        .attr("choke", p.choke)
                        .attr("synth", values(&p.synth))
                        .attr("kick", values(&p.kick))
                        .attr("sample", values(&p.sample))
                        .attr_opt("preset", p.preset.as_deref())
                }))
                .children(kit.patterns.iter().map(drum_pattern_element))
        }))
        .children(d.sampler.iter().map(|s| sampler::element(s, with_media)))
        .children(d.pattern.iter().map(pattern_element))
        .children(d.script.iter().map(script_element));
    match &d.plugin {
        None => el.children(d.params.iter().map(|p| Element::new("param").attr("name", &p.name).attr("value", p.value))).children(
            d.samples.iter().enumerate().filter_map(|(slot, m)| m.as_ref().map(|m| (slot, m))).map(|(slot, media)| {
                with_media(Element::new("sample").attr("slot", slot), media)
            }),
        ),
        Some(plugin) => el
            .attr("kind", d.kind.key())
            .attr("pluginFormat", plugin.format.key())
            .attr("pluginId", &plugin.id)
            .attr("pluginPath", plugin.path.display())
            .attr_opt("state", plugin.state.as_ref().filter(|_| with_state).map(|_| state_entry(d.id)))
            .children(d.params.iter().map(|p| {
                Element::new("param")
                    .attr("id", p.id)
                    .attr("name", &p.name)
                    .attr("min", p.min)
                    .attr("max", p.max)
                    .attr("default", p.denormalize(p.default))
                    .attr("value", p.value)
                    .attr_opt("labels", (!p.labels.is_empty()).then(|| p.labels.join("|")))
            })),
    }
}

fn read_extra(x: &Element) -> Result<crate::model::Extra, String> {
    let range: Vec<f64> = x.get("range").unwrap_or("0 1").split_whitespace().filter_map(|v| v.parse().ok()).collect();
    let mut curves = Vec::new();
    for c in x.all("curve") {
        let colour: Vec<u8> = c.get("colour").unwrap_or("200 200 200").split_whitespace().filter_map(|v| v.parse().ok()).collect();
        let points = c
            .get("points")
            .unwrap_or_default()
            .split_whitespace()
            .filter_map(|p| p.split_once(':'))
            .filter_map(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
            .collect();
        curves.push(crate::model::ExtraCurve { label: c.get("label").unwrap_or_default().to_string(), colour: [colour.first().copied().unwrap_or(200), colour.get(1).copied().unwrap_or(200), colour.get(2).copied().unwrap_or(200)], points });
    }
    Ok(crate::model::Extra {
        name: x.req("name")?.to_string(),
        label: x.get("label").unwrap_or_default().to_string(),
        mode: x.get("mode").unwrap_or("line").to_string(),
        text: x.get("text").unwrap_or_default().to_string(),
        curves,
        range: (range.first().copied().unwrap_or(0.0), range.get(1).copied().unwrap_or(1.0)),
    })
}

/// Whether it is a Kick Synth saved before it was made anew, with the parameters it had then.
fn is_old_kick(d: &Element) -> bool {
    d.get("type") == Some("Kick Synth") && d.all("param").any(|p| p.get("name") == Some(kick::old::TELLS))
}

fn read_device(d: &Element, ids: &mut Ids, blobs: &mut dyn FnMut(&str) -> Option<Vec<u8>>) -> Result<Option<Device>, String> {
    let id = ids.read(d)?;
    let mut inputs = Vec::new();
    for i in d.all("input") {
        inputs.push(crate::model::VideoInput {
            clip: i.req("clip")?.to_string(),
            label: i.get("label").unwrap_or_default().to_string(),
            mask: i.parse_or("mask", false)?,
            optional: i.parse_or("optional", true)?,
            main: i.parse_or("main", false)?,
            source: i.get("track").and_then(|v| v.parse().ok()).map(Uid),
        });
    }
    let extras = d.all("extra").map(read_extra).collect::<Result<Vec<_>, _>>()?;

    let branch = d.get("branch").and_then(|v| {
        let (source, output) = v.split_once(' ')?;
        Some(crate::model::Branch { source: Uid(source.parse().ok()?), output: output.parse().ok()? })
    });
    let stands_in_for = d.get("standsInFor").and_then(|v| v.parse().ok()).map(Uid);
    let folded = d.parse_or("folded", false)?;
    let modulators_folded = d.parse_or("modulatorsFolded", false)?;
    let Some(format) = d.get("pluginFormat") else {
        let Some(mut device) = Device::create(d.req("type")?, id) else {
            return Ok(None);
        };
        device.enabled = d.parse_or("enabled", true)?;
        device.sidechain = d.get("sidechain").and_then(crate::model::AudioSource::from_key);
        device.preset = d.get("preset").map(str::to_string);
        device.branch = branch;
        device.stands_in_for = stands_in_for;
        device.folded = folded;
        device.modulators_folded = modulators_folded;
        device.inputs = inputs;
        device.extras = extras;
        if let (Some(cycle), Some(c)) = (device.cycle.as_mut(), d.find("cycle")) {
            *cycle = read_cycle(c)?;
        }
        for (part, shape) in read_shapes(d)? {
            if let Some(mine) = device.shapes.get_mut(part as usize) {
                *mine = shape;
            }
        }
        device.tuning = d.find("tuning").and_then(read_tuning);
        if let (Some(kit), Some(k)) = (device.kit.as_mut(), d.find("kit")) {
            let values = |el: &Element, key: &str, into: &mut Vec<f32>| {
                for (slot, v) in into.iter_mut().zip(el.get(key).unwrap_or_default().split_whitespace()) {
                    if let Ok(v) = v.parse::<f32>() {
                        *slot = v.clamp(0.0, 1.0);
                    }
                }
            };
            for (pad, el) in kit.pads.iter_mut().zip(k.all("pad")) {
                pad.name = el.get("name").unwrap_or_default().to_string();
                pad.note = el.parse::<u8>("note")?.min(127);
                pad.source = el.get("source").and_then(Source::from_key).ok_or("a pad plays synth, kick or sample")?;
                pad.choke = el.parse_or("choke", 0u8)?.min(4);
                values(el, "synth", &mut pad.synth);
                match el.get("kick").map(|v| v.split_whitespace().filter_map(|v| v.parse().ok()).collect::<Vec<f32>>()) {
                    Some(was) if was.len() == kick::old::params().len() => pad.kick = kick::old::from_values(&was),
                    _ => values(el, "kick", &mut pad.kick),
                }
                values(el, "sample", &mut pad.sample);
                pad.preset = el.get("preset").map(str::to_string);
            }
            kit.patterns = k.all("drumPattern").take(PATTERNS).map(read_drum_pattern).collect::<Result<_, _>>()?;
        }
        if let (Some(zones), Some(s)) = (device.sampler.as_mut(), d.find("sampler")) {
            *zones = sampler::read(s, |el| el.get("media").map(|id| media_ref(id, el.get("file"))))?;
        }
        if let (Some(pattern), Some(p)) = (device.pattern.as_mut(), d.find("pattern")) {
            *pattern = read_pattern(p)?;
        }
        if let (Some(script), Some(s)) = (&device.script, d.find("script")) {
            let script = read_script(s, script.language)?;
            device.set_script(script);
        }
        for p in d.all("param") {
            let name = p.req("name")?;
            if let Some(param) = device.params.iter_mut().find(|x| x.name == name) {
                param.value = p.parse::<f32>("value")?.clamp(0.0, 1.0);
            }
        }
        if is_old_kick(d) {
            let mut was = kick::old::params();
            for p in d.all("param") {
                if let Some(param) = was.iter_mut().find(|x| Some(x.name.as_str()) == p.get("name")) {
                    param.value = p.parse::<f32>("value")?.clamp(0.0, 1.0);
                }
            }
            device.params = kick::old::converted(&was);
        }
        for sample in d.all("sample") {
            let slot: usize = sample.parse("slot")?;
            if let (Some(target), Some(id)) = (device.samples.get_mut(slot), sample.get("media")) {
                *target = Some(media_ref(id, sample.get("file")));
            }
        }
        return Ok(Some(device));
    };
    let Some(format) = PluginFormat::from_key(format) else { return Ok(None) };
    let mut params = Vec::new();
    for p in d.all("param") {
        let mut param = Param::new(p.req("name")?, p.parse("min")?, p.parse("max")?, p.parse("default")?, "");
        if let Some(labels) = p.get("labels") {
            param.labels = labels.split('|').map(String::from).collect();
        }
        param.id = p.parse("id")?;
        param.value = p.parse::<f32>("value")?.clamp(0.0, 1.0);
        params.push(param);
    }
    Ok(Some(Device {
        id,
        preset: d.get("preset").map(str::to_string),
        folded,
        modulators_folded,
        samples: Vec::new(),
        sidechain: d.get("sidechain").and_then(crate::model::AudioSource::from_key),
        inputs,
        extras,
        modulators: Vec::new(),
        cycle: None,
        shapes: Vec::new(),
        tuning: None,
        pattern: None,
        kit: None,
        sampler: None,
        script: None,
        branch,
        stands_in_for,
        spare: Default::default(),
        name: d.req("type")?.to_string(),
        kind: d.get("kind").and_then(DeviceKind::from_key).unwrap_or(DeviceKind::AudioFx),
        enabled: d.parse_or("enabled", true)?,
        params,
        plugin: Some(PluginRef {
            format,
            id: d.req("pluginId")?.to_string(),
            path: PathBuf::from(d.get("pluginPath").unwrap_or_default()),
            state: d.get("state").and_then(blobs).map(Into::into),
        }),
    }))
}

fn warp_element(m: &crate::model::WarpMarker) -> Element {
    Element::new("warp").attr("id", m.id).attr("beat", m.beat).attr("source", m.source)
}

fn read_warp(el: &Element) -> Result<Vec<crate::model::WarpMarker>, String> {
    let markers = el.all("warp").map(|w| Ok(crate::model::WarpMarker { id: w.parse("id")?, beat: w.parse("beat")?, source: w.parse("source")? })).collect::<Result<_, String>>()?;
    Ok(crate::model::saved_markers(markers))
}

fn note_element(n: &Note) -> Element {
    let el = Element::new("note").attr("id", n.id).attr("pitch", n.pitch).attr("start", n.start).attr("length", n.length).attr("velocity", n.velocity).attr_opt("pan", (n.pan != 0.0).then_some(n.pan));
    // Each expression's points, as automation's are.
    el.children(crate::model::ExpressionKind::ALL.into_iter().filter(|k| !n.curve(*k).is_empty()).map(|k| Element::new(k.key()).children(n.curve(k).iter().map(point_element))))
}

/// A note of an audio clip's file that is changed. What was found of it is saved with it: where it
/// is, and the pitch it is moved from.
fn pitch_element(n: &crate::model::PitchNote) -> Element {
    let plain = crate::model::PitchEdit::default();
    let set = |v: f64, plain: f64| (v != plain).then_some(v);
    Element::new("pitch")
        .attr("id", n.id)
        .attr("start", n.start)
        .attr("end", n.end)
        .attr("from", n.pitch)
        .attr_opt("shift", set(n.edit.shift, plain.shift))
        .attr_opt("drift", set(n.edit.drift, plain.drift))
        .attr_opt("vibrato", set(n.edit.vibrato, plain.vibrato))
        .attr_opt("formant", set(n.edit.formant, plain.formant))
        .attr_opt("gain", set(n.edit.gain, plain.gain))
}

fn read_pitch(el: &Element) -> Result<crate::model::PitchEdits, String> {
    let plain = crate::model::PitchEdit::default();
    let read = |n: &Element| {
        let edit = crate::model::PitchEdit {
            shift: n.parse_or("shift", plain.shift)?,
            drift: n.parse_or("drift", plain.drift)?,
            vibrato: n.parse_or("vibrato", plain.vibrato)?,
            formant: n.parse_or("formant", plain.formant)?,
            gain: n.parse_or("gain", plain.gain)?,
        };
        Ok(crate::model::PitchNote { id: n.parse("id")?, start: n.parse("start")?, end: n.parse("end")?, pitch: n.parse("from")?, edit })
    };
    Ok(crate::model::PitchEdits::from_saved(el.all("pitch").map(read).collect::<Result<_, String>>()?))
}

fn read_notes(el: &Element) -> Result<Vec<Note>, String> {
    let mut notes = Vec::new();
    for n in el.all("note") {
        let mut note = Note::new(n.parse("pitch")?, n.parse("start")?, n.parse("length")?, n.parse_or("velocity", 0.8)?);
        note.pan = n.parse_or("pan", 0.0f32)?.clamp(-1.0, 1.0);
        note.id = match n.get("id") {
            Some(_) => n.parse("id")?,
            None => crate::model::fresh_note_id(&notes),
        };
        for kind in crate::model::ExpressionKind::ALL {
            if let Some(curve) = n.find(kind.key()) {
                *note.curve_mut(kind) = curve.all("point").map(read_point).collect::<Result<_, _>>()?;
                crate::model::sort_points(note.curve_mut(kind));
            }
        }
        notes.push(note);
    }
    Ok(notes)
}

fn clip_element(clip: &Clip) -> Element {
    let kind = match clip.kind() {
        ClipKind::Midi => "midi",
        ClipKind::Audio => "audio",
        ClipKind::Video => "video",
        ClipKind::Animation => "animation",
    };
    let el = Element::new("clip")
        .attr("id", clip.id.0)
        .attr_opt("link", clip.link.map(|l| l.0))
        .attr("kind", kind)
        .attr("name", &clip.name)
        .attr_opt("color", clip.color.map(color_hex))
        .attr("start", clip.start)
        .attr("length", clip.length)
        .attr("offset", clip.offset)
        .attr("muted", clip.muted)
        .attr_opt("loopStart", clip.loop_region.map(|r| r.0))
        .attr_opt("loopEnd", clip.loop_region.map(|r| r.1))
        .attr_opt("loopFadeIn", (clip.loop_fades.0 > 0.0).then_some(clip.loop_fades.0))
        .attr_opt("loopFadeOut", (clip.loop_fades.1 > 0.0).then_some(clip.loop_fades.1))
        .attr_opt("fadeIn", (clip.fade_in > 0.0).then_some(clip.fade_in))
        .attr_opt("fadeOut", (clip.fade_out > 0.0).then_some(clip.fade_out));
    let el = match &clip.content {
        ClipContent::Midi(midi) => el
            .children(midi.notes.iter().map(note_element))
            .children(midi.takes.iter().map(|t| Element::new("take").attr("id", t.id).children(t.notes.iter().map(note_element))))
            .children(midi.comp.iter().map(|c| Element::new("comp").attr("start", c.start).attr("end", c.end).attr("take", c.take)))
            .children(midi.layers.iter().map(layer_element)),
        ClipContent::Animation(drawing) => el.children(drawing.frames.iter().map(|f| {
            Element::new("frame").attr("beat", f.beat).attr_opt("tween", f.tween.then_some(true)).children(f.strokes.iter().map(|s| {
                Element::new("stroke")
                    .attr("color", format!("#{:02x}{:02x}{:02x}{:02x}", s.color[0], s.color[1], s.color[2], s.color[3]))
                    .attr("size", s.size)
                    .attr_opt("taper", (s.taper > 0.0).then_some(s.taper))
                    .attr_opt("erase", s.erase.then_some(true))
                    .attr("points", s.points.iter().map(|p| format!("{:.5},{:.5}", p[0], p[1])).collect::<Vec<_>>().join(" "))
            }))
        }))
        .children(drawing.markers.iter().map(warp_element)),
        ClipContent::Audio(media) | ClipContent::Video(media) => el
            .attr_opt("media", media.id.clone().or_else(|| media.path.as_deref().map(crate::media_store::id_for)))
            .attr_opt("file", media_name(media))
            .attr("gain", media.gain)
            .attr("stretch", media.stretch.key())
            .attr_opt("tempo", media.tempo)
            .attr_opt("picture", matches!(clip.content, ClipContent::Video(_)).then(|| media.picture.key()))
            .children(media.markers.iter().map(warp_element))
            .children(media.takes.iter().map(|t| {
                Element::new("take")
                    .attr("id", t.id)
                    .attr_opt("media", t.media.clone().or_else(|| t.path.as_deref().map(crate::media_store::id_for)))
                    .attr_opt("file", t.path.as_deref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()))
                    .attr("shift", t.shift)
                    .children(t.pitch.iter().map(pitch_element))
            }))
            .children(media.pitch.iter().map(pitch_element))
            .children(media.comp.iter().map(|c| Element::new("comp").attr("start", c.start).attr("end", c.end).attr("take", c.take))),
    };
    let slices = clip.content.slices();
    if slices.is_empty() {
        return el;
    }
    let reversed_cuts = slices.reversed_cuts().iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" ");
    el.child(Element::new("slices").attr("from", slices.extent.0).attr("to", slices.extent.1).attr_opt("reversedCuts", (!reversed_cuts.is_empty()).then_some(reversed_cuts)).children(slices.iter().map(|s| {
        Element::new("slice")
            .attr("id", s.id)
            .attr("start", s.start)
            .attr("length", s.length)
            .attr("source", s.source)
            .attr_opt("reversed", s.reversed.then_some(true))
            .attr_opt("fadeIn", (s.fade_in > 0.0).then_some(s.fade_in))
            .attr_opt("fadeOut", (s.fade_out > 0.0).then_some(s.fade_out))
            .attr_opt("crossfade", (s.crossfade > 0.0).then_some(s.crossfade))
            .attr_opt("gain", (s.gain != 1.0).then_some(s.gain))
    })))
}

/// A clip of the bank: the clip as it was last, with what it was last on.
fn bank_element(entry: &crate::model::Banked) -> Element {
    clip_element(&entry.clip).attr("follows", entry.follows.0).attr("track", entry.track.0).attr_opt("trackName", entry.track_name.as_ref())
}

fn read_banked(el: &Element, ids: &mut Ids) -> Result<crate::model::Banked, String> {
    Ok(crate::model::Banked { clip: read_clip(el, ids)?, follows: Uid(el.parse("follows")?), track: Uid(el.parse("track")?), track_name: el.get("trackName").map(String::from) })
}

/// A clip of the Clip Launcher, with the place of its slot.
fn slot_element(slot: &crate::model::Slot) -> Element {
    clip_element(&slot.clip).attr("track", slot.track.0).attr("row", slot.row)
}

fn read_slot(el: &Element, ids: &mut Ids) -> Result<crate::model::Slot, String> {
    Ok(crate::model::Slot { clip: read_clip(el, ids)?, track: Uid(el.parse("track")?), row: el.parse("row")? })
}

fn media_name(media: &crate::model::MediaRef) -> Option<String> {
    media.path.as_deref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned())
}

/// `el` with the file of a device's that it plays.
fn with_media(el: Element, media: &MediaRef) -> Element {
    el.attr_opt("media", media.id.clone().or_else(|| media.path.as_deref().map(crate::media_store::id_for))).attr_opt("file", media_name(media))
}

fn collect_media(el: &Element, out: &mut std::collections::BTreeMap<String, String>) {
    match el.name.as_str() {
        "clip" | "sample" | "take" | "zone" | "loop" => {
            if let Some(id) = el.get("media") {
                out.entry(id.to_string()).or_insert_with(|| el.get("file").unwrap_or("media").to_string());
            }
        }
        "set" if el.get("key") == Some("media") => {
            for key in ["old", "new"] {
                if let Some(id) = el.get(key) {
                    out.entry(id.to_string()).or_insert_with(|| "media".to_string());
                }
            }
        }
        _ => {}
    }
    for child in &el.children {
        collect_media(child, out);
    }
}

/// The media in an element, by id.
pub fn media_in(el: &Element) -> Vec<String> {
    let mut media = std::collections::BTreeMap::new();
    collect_media(el, &mut media);
    media.into_keys().collect()
}

fn track_element(name: &str, track: &Track, with_state: bool) -> Element {
    Element::new(name)
        .attr("id", track.id.0)
        .attr("name", &track.name)
        .attr("color", color_hex(track.color))
        .attr("mute", track.mute)
        .attr("solo", track.solo)
        .attr_opt("invert", track.invert.then_some(true))
        .attr("arm", track.arm)
        .attr_opt("input", (track.input != crate::model::TrackInput::None).then(|| track.input.key()))
        .attr_opt("monitor", (track.monitor != crate::model::Monitor::Auto).then(|| track.monitor.key()))
        .attr("height", track.height)
        .attr("automationOpen", track.automation_open)
        .attr("ownProcess", track.own_process)
        .attr_opt("group", track.group.then_some(true))
        .attr_opt("return", track.is_return.then_some(true))
        .attr_opt("parent", track.parent.map(|p| p.0))
        .attr_opt("collapsed", track.collapsed.then_some(true))
        .child(Element::new("volume").attr("value", track.volume.value))
        .child(Element::new("pan").attr("value", track.pan.value))
        .child(Element::new("sends").children(track.sends.iter().filter(|s| !s.untouched()).map(|s| Element::new("send").attr("to", s.to.0).attr("value", s.amount.value).attr_opt("pre", s.pre.then_some(true)))))
        .child(Element::new("clips").children(track.clips.iter().map(clip_element)))
        .child(Element::new("devices").children(track.devices.iter().map(|d| {
            device_element(d, with_state).children(d.modulators.iter().map(|m| {
                Element::new("modulator")
                    .attr("id", m.id)
                    .attr_opt("source", (m.source != crate::model::ModSource::Cycle).then(|| m.source.key()))
                    .attr("length", m.length)
                    .children(m.points.iter().map(point_element))
                    .children(followed_element(m))
                    .children(m.targets.iter().map(|t| target_element("target", track, t.target).attr("amount", t.amount)))
            }))
        })))
        .child(Element::new("automation").children(track.automation.iter().map(|lane| target_element("lane", track, lane.target).children(lane.points.iter().map(point_element)))))
}

/// What an Audio modulator follows and how, also for one that something else moves that was set to.
fn followed_element(m: &crate::model::Modulator) -> Option<Element> {
    let set = m.source == crate::model::ModSource::Audio || m.follow != crate::model::Follow::default();
    set.then(|| follow_element(&m.follow))
}

fn follow_element(follow: &crate::model::Follow) -> Element {
    Element::new("follow")
        .attr_opt("from", follow.from.map(|s| s.key()))
        .children(follow.params.iter().map(|p| Element::new("param").attr("name", &p.name).attr("value", p.written())))
}

/// What `follow_element` wrote in `m`; as it is to start where nothing was.
fn read_follow(m: &Element) -> Result<crate::model::Follow, String> {
    let mut follow = crate::model::Follow::default();
    let Some(el) = m.find("follow") else { return Ok(follow) };
    follow.from = el.get("from").map(|key| crate::model::AudioSource::from_key(key).ok_or_else(|| format!("nothing to follow called {key}"))).transpose()?;
    for saved in el.all("param") {
        let name = saved.req("name")?;
        let Some(p) = follow.params.iter_mut().find(|p| p.name == name) else { continue };
        p.value = p.read(saved.req("value")?).ok_or_else(|| format!("{name} can't be {}", saved.req("value").unwrap_or_default()))?;
    }
    Ok(follow)
}

/// A clip's note layer.
fn layer_element(l: &crate::model::note_ops::NoteLayer) -> Element {
    let s = &l.settings;
    Element::new("layer")
        .attr("id", l.id.0)
        .attr("kind", l.kind.key())
        .attr("start", l.start)
        .attr("end", l.end)
        .attr("grid", l.grid)
        .attr("enabled", l.enabled)
        .attr("strength", s.strength)
        .attr("ends", s.ends)
        .attr("pattern", s.pattern.key())
        .attr("accent", s.accent)
        .attr("direction", s.direction.key())
        .attr("octaves", s.octaves)
        .attr("gate", s.gate)
        .attr("gap", s.gap)
        .attr("glide", s.glide)
        .attr("spread", s.spread)
        .attr("ramp", s.ramp)
        .attr("velocity", s.velocity)
        .attr("pan", s.pan)
        .attr("pressure", s.pressure)
        .attr("timbre", s.timbre)
        .attr("seed", s.seed)
}

fn ids_string<'a>(ids: impl Iterator<Item = &'a Uid>) -> Option<String> {
    let s = ids.map(|i| i.0.to_string()).collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

fn selection_element(s: &Selection) -> Element {
    Element::new("selection")
        .attr_opt("track", s.track.map(|t| t.0))
        .attr_opt("tracks", ids_string(s.tracks.iter()))
        .attr_opt("clips", ids_string(s.clips.iter()))
        .attr_opt("clip", s.editor_clip.map(|c| c.0))
        .attr_opt("lane", s.lane.map(|(t, l)| format!("{}:{l}", t.0)))
        .attr_opt(
            "notes",
            Some(s.notes.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" ")).filter(|n| !n.is_empty()),
        )
        .attr_opt("timeStart", s.time.map(|t| t.start))
        .attr_opt("timeEnd", s.time.map(|t| t.end))
        .attr_opt("timeTracks", ids_string(s.time_tracks.iter()))
        .attr_opt("devices", ids_string(s.devices.iter()))
}

fn parse_ids<T: std::str::FromStr>(s: Option<&str>) -> Result<Vec<T>, String> {
    s.unwrap_or_default()
        .split_whitespace()
        .map(|v| v.parse().map_err(|_| format!("invalid id list {v}")))
        .collect()
}

fn read_selection(el: Option<&Element>) -> Result<Selection, String> {
    let Some(el) = el else { return Ok(Selection::default()) };
    let mut s = Selection {
        track: el.get("track").map(|v| v.parse().map(Uid)).transpose().map_err(|_| "invalid selection track")?,
        clips: parse_ids::<u64>(el.get("clips"))?.into_iter().map(Uid).collect(),
        tracks: parse_ids::<u64>(el.get("tracks"))?.into_iter().map(Uid).collect(),
        editor_clip: el.get("clip").map(|v| v.parse().map(Uid)).transpose().map_err(|_| "invalid selection clip")?,
        notes: parse_ids::<u32>(el.get("notes"))?.into_iter().collect(),
        time_tracks: parse_ids::<u64>(el.get("timeTracks"))?.into_iter().map(Uid).collect(),
        devices: parse_ids::<u64>(el.get("devices"))?.into_iter().map(Uid).collect(),
        ..Selection::default()
    };
    if let Some((t, l)) = el.get("lane").and_then(|v| v.split_once(':')) {
        s.lane = Some((Uid(t.parse().map_err(|_| "invalid lane")?), l.parse().map_err(|_| "invalid lane")?));
    }
    if let (Some(start), Some(end)) = (el.get("timeStart"), el.get("timeEnd")) {
        s.time = Some(TimeSelection {
            start: start.parse().map_err(|_| "invalid time selection")?,
            end: end.parse().map_err(|_| "invalid time selection")?,
        });
    }
    Ok(s)
}

fn settings_element(s: &Settings) -> Element {
    Element::new("settings")
        .attr("metronome", s.metronome)
        .attr("comping", s.comping)
        .attr("countIn", s.count_in)
        .attr("inputQuantize", s.input_quantize)
        .attr("renderFormat", &s.render_format)
        .attr("renderHeight", s.render_height)
        .attr("renderFps", s.render_fps)
        .attr("renderLoop", s.render_loop)
        .attr("renderTail", s.render_tail)
}

fn read_scale(el: &Element) -> Result<Option<crate::model::Scale>, String> {
    let Some(kind) = el.get("scale") else { return Ok(None) };
    let kind = crate::model::ScaleKind::from_key(kind).ok_or_else(|| format!("Unknown scale {kind}"))?;
    Ok(Some(crate::model::Scale { root: el.parse::<u8>("scaleRoot")? % 12, kind }))
}

fn read_settings(el: Option<&Element>) -> Result<Settings, String> {
    let mut s = Settings::default();
    let Some(el) = el else { return Ok(s) };
    s.metronome = el.parse_or("metronome", s.metronome)?;
    s.comping = el.parse_or("comping", s.comping)?;
    s.count_in = el.parse_or("countIn", s.count_in)?;
    s.input_quantize = el.parse_or("inputQuantize", s.input_quantize)?;
    s.render_format = el.get("renderFormat").unwrap_or(&s.render_format).to_string();
    s.render_height = el.parse_or("renderHeight", s.render_height)?;
    s.render_fps = el.parse_or("renderFps", s.render_fps)?;
    s.render_loop = el.parse_or("renderLoop", s.render_loop)?;
    s.render_tail = el.parse_or("renderTail", s.render_tail)?;
    Ok(s)
}

pub fn document(project: &Project, selection: &Selection, with_state: bool) -> Element {
    Element::new("mmsp")
        .attr("version", VERSION)
        .child(
            Element::new("project")
                .attr("tempo", project.tempo)
                .attr("beatsPerBar", project.beats_per_bar)
                .attr("loopStart", project.loop_range.0)
                .attr("loopEnd", project.loop_range.1)
                .attr_opt("scaleRoot", project.scale.map(|s| s.root))
                .attr_opt("scale", project.scale.map(|s| s.kind.key()))
                .attr_opt("swing", (project.swing > 0.0).then_some(project.swing))
                .attr("swingUnit", project.swing_unit)
                .attr("nextId", project.next_id())
                .children(project.sections.iter().map(|m| {
                    Element::new("section")
                        .attr("start", m.start)
                        .attr("beatsPerBar", m.beats_per_bar)
                        .attr_opt("swing", (m.swing > 0.0).then_some(m.swing))
                        .attr("swingUnit", m.swing_unit)
                        .attr_opt("scaleRoot", m.scale.map(|s| s.root))
                        .attr_opt("scale", m.scale.map(|s| s.kind.key()))
                }))
                .child(Element::new("tracks").children(project.tracks.iter().map(|t| track_element("track", t, with_state))))
                .child(track_element("master", &project.master, with_state))
                .child(Element::new("bank").children(project.bank.iter().map(bank_element)))
                .child(Element::new("launcher").attr_opt("rows", (project.slot_rows > MIN_LAUNCHER_ROWS).then_some(project.slot_rows)).children(project.slots.iter().map(slot_element)))
                .child(settings_element(&project.settings)),
        )
        .child(selection_element(selection))
}


struct Ids(u64);

impl Ids {
    fn read(&mut self, el: &Element) -> Result<Uid, String> {
        let id: u64 = el.parse("id")?;
        self.0 = self.0.max(id.checked_add(1).ok_or("an id out of range")?);
        Ok(Uid(id))
    }
}

fn read_clip(el: &Element, ids: &mut Ids) -> Result<Clip, String> {
    let kind = match el.req("kind")? {
        "midi" => ClipKind::Midi,
        "audio" => ClipKind::Audio,
        "video" => ClipKind::Video,
        "animation" => ClipKind::Animation,
        other => return Err(format!("Unknown clip kind {other}")),
    };
    let mut clip = Clip::new(
        ids.read(el)?,
        el.req("name")?.to_string(),
        kind,
        el.parse("start")?,
        el.parse("length")?,
    );
    clip.color = el.get("color").map(parse_color).transpose()?.filter(|c| *c != kind.default_color());
    clip.offset = el.parse_or("offset", 0.0)?;
    clip.muted = el.parse_or("muted", false)?;
    clip.link = el.get("link").and_then(|v| v.parse::<u64>().ok()).map(|l| {
        // New ids are handed out past every link too, so a fresh link never merges with a saved one.
        ids.0 = ids.0.max(l.saturating_add(1));
        Uid(l)
    });
    if el.get("loopStart").is_some() {
        clip.loop_region = Some((el.parse("loopStart")?, el.parse("loopEnd")?));
    }
    clip.loop_fades = (el.parse_or("loopFadeIn", 0.0)?, el.parse_or("loopFadeOut", 0.0)?);
    clip.fade_in = el.parse_or("fadeIn", 0.0)?;
    clip.fade_out = el.parse_or("fadeOut", 0.0)?;
    match &mut clip.content {
        ClipContent::Midi(midi) => {
            midi.notes = read_notes(el)?;
            for t in el.all("take") {
                midi.takes.push(crate::model::Take { id: t.parse("id")?, notes: read_notes(t)? });
            }
            midi.set_comp(el.all("comp").map(|c| Ok(crate::model::CompSegment { start: c.parse("start")?, end: c.parse("end")?, take: c.parse("take")? })).collect::<Result<_, String>>()?);
            for l in el.all("layer") {
                midi.layers.push(read_layer(l, ids)?);
            }
        }
        ClipContent::Animation(drawing) => {
            for f in el.all("frame") {
                let mut strokes = Vec::new();
                for s in f.all("stroke") {
                    let color = s.req("color")?;
                    let hex = color.strip_prefix('#').filter(|h| h.len() == 8).and_then(|h| u32::from_str_radix(h, 16).ok()).ok_or_else(|| format!("Bad stroke colour {color}"))?;
                    let points = s
                        .req("points")?
                        .split_whitespace()
                        .map(|p| {
                            let (x, y) = p.split_once(',').ok_or_else(|| format!("Bad stroke point {p}"))?;
                            Ok([x.parse().map_err(|_| format!("Bad stroke point {p}"))?, y.parse().map_err(|_| format!("Bad stroke point {p}"))?])
                        })
                        .collect::<Result<Vec<[f32; 2]>, String>>()?;
                    strokes.push(crate::model::Stroke { color: hex.to_be_bytes(), size: s.parse("size")?, points, taper: s.parse_or("taper", 0.0f32)?.clamp(0.0, 1.0), erase: s.parse_or("erase", false)? });
                }
                drawing.frames.push(crate::model::Frame { beat: f.parse("beat")?, strokes: std::sync::Arc::new(strokes), tween: f.parse_or("tween", false)? });
            }
            drawing.markers = read_warp(el)?;
            drawing.sort();
        }
        ClipContent::Audio(media) | ClipContent::Video(media) => {
            if let Some(id) = el.get("media") {
                *media = media_ref(id, el.get("file"));
            }
            media.gain = el.parse_or("gain", 1.0)?;
            media.stretch = el.get("stretch").and_then(crate::model::StretchMode::from_key).unwrap_or(crate::model::StretchMode::Off);
            media.tempo = el.get("tempo").map(|_| el.parse("tempo")).transpose()?;
            media.picture = el.get("picture").and_then(crate::model::PictureMode::from_key).unwrap_or(crate::model::PictureMode::Hold);
            media.markers = read_warp(el)?;
            media.pitch = read_pitch(el)?;
            for t in el.all("take") {
                let file = t.get("media").map(|id| media_ref(id, t.get("file")));
                media.takes.push(crate::model::AudioTake {
                    id: t.parse("id")?,
                    path: file.as_ref().and_then(|f| f.path.clone()),
                    media: file.and_then(|f| f.id),
                    shift: t.parse_or("shift", 0.0)?,
                    pitch: read_pitch(t)?,
                });
            }
            media.set_comp(el.all("comp").map(|c| Ok(crate::model::CompSegment { start: c.parse("start")?, end: c.parse("end")?, take: c.parse("take")? })).collect::<Result<_, String>>()?);
        }
    }
    if let Some(list) = el.find("slices") {
        let slices = list
            .all("slice")
            .map(|c| {
                Ok(crate::model::Slice {
                    id: c.parse("id")?,
                    start: c.parse("start")?,
                    length: c.parse("length")?,
                    source: c.parse("source")?,
                    reversed: c.parse_or("reversed", false)?,
                    fade_in: c.parse_or("fadeIn", 0.0)?,
                    fade_out: c.parse_or("fadeOut", 0.0)?,
                    crossfade: c.parse_or("crossfade", 0.0)?,
                    gain: c.parse_or("gain", 1.0)?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let reversed_cuts = list.get("reversedCuts").map(|t| t.split_whitespace().filter_map(|c| c.parse().ok()).collect()).unwrap_or_default();
        *clip.content.slices_mut() = crate::model::Slices::from_saved(slices, (list.parse("from")?, list.parse("to")?), reversed_cuts);
    }
    Ok(clip)
}

fn read_track(el: &Element, ids: &mut Ids, blobs: &mut dyn FnMut(&str) -> Option<Vec<u8>>) -> Result<Track, String> {
    let mut track = Track::new(ids.read(el)?, el.req("name")?, parse_color(el.req("color")?)?);
    track.mute = el.parse_or("mute", false)?;
    track.solo = el.parse_or("solo", false)?;
    track.invert = el.parse_or("invert", false)?;
    track.arm = el.parse_or("arm", false)?;
    track.input = match el.get("input") {
        Some(key) => crate::model::TrackInput::from_key(key).ok_or_else(|| format!("unknown input {key}"))?,
        None => crate::model::TrackInput::None,
    };
    track.monitor = match el.get("monitor") {
        Some(key) => crate::model::Monitor::from_key(key).ok_or_else(|| format!("unknown monitoring {key}"))?,
        None => crate::model::Monitor::Auto,
    };
    track.height = el.parse_or("height", 64.0)?;
    track.automation_open = el.parse_or("automationOpen", false)?;
    track.own_process = el.parse_or("ownProcess", false)?;
    track.group = el.parse_or("group", false)?;
    track.is_return = el.parse_or("return", false)?;
    track.parent = el.get("parent").and_then(|p| p.parse().ok()).map(Uid);
    track.collapsed = el.parse_or("collapsed", false)?;
    if let Some(v) = el.find("volume") {
        track.volume.value = v.parse("value")?;
    }
    if let Some(p) = el.find("pan") {
        track.pan.value = p.parse("value")?;
    }
    // Each goes by its return's name once all tracks are there (see `Project::tidy`).
    for s in el.nested("sends", "send") {
        let mut send = crate::model::TrackSend::new(Uid(s.parse("to")?), "");
        send.amount.value = s.parse("value")?;
        send.pre = s.parse_or("pre", false)?;
        track.sends.push(send);
    }
    for c in el.nested("clips", "clip") {
        track.clips.push(read_clip(c, ids)?);
    }
    for d in el.nested("devices", "device") {
        if let Some(device) = read_device(d, ids, blobs)? {
            track.devices.push(device);
        }
    }
    // What moves the pitch of a Kick Synth saved with another range has it where it was.
    let old_kicks: Vec<Uid> = el.nested("devices", "device").filter(|d| is_old_kick(d)).filter_map(|d| d.parse("id").ok().map(Uid)).collect();
    let old_pitch = |target: &ParamTarget| matches!(target, ParamTarget::Device { device, param: kick::PITCH } if old_kicks.contains(device));
    // Modulators can move parameters of any device on the track, so they are read once all are.
    for d in el.nested("devices", "device") {
        let id = Uid(d.parse("id")?);
        let mut modulators = Vec::new();
        for m in d.all("modulator") {
            let source = match m.get("source") {
                Some(key) => crate::model::ModSource::from_key(key).ok_or_else(|| format!("unknown modulator source {key}"))?,
                None => crate::model::ModSource::Cycle,
            };
            // One saved without an id of its own gets one.
            let id = match m.get("id") {
                Some(_) => m.parse("id")?,
                None => crate::model::ids::past(modulators.iter().map(|m: &crate::model::Modulator| m.id)),
            };
            let mut modulator = crate::model::Modulator { id, source, length: m.parse("length")?, points: m.all("point").map(read_point).collect::<Result<_, _>>()?, follow: read_follow(m)?, targets: Vec::new() };
            crate::model::sort_points(&mut modulator.points);
            for t in m.all("target") {
                if let Some(target) = read_target(t, &track)? {
                    let amount = t.parse::<f32>("amount")?.clamp(-1.0, 1.0);
                    let amount = if old_pitch(&target) { kick::old::pitch_reach(amount) } else { amount };
                    modulator.targets.push(crate::model::Modulation { target, amount });
                }
            }
            modulators.push(modulator);
        }
        if let Some(device) = track.devices.iter_mut().find(|x| x.id == id) {
            device.modulators = modulators;
        }
    }
    for l in el.nested("automation", "lane") {
        let Some(target) = read_target(l, &track)? else { continue };
        let moved = old_pitch(&target);
        let mut lane = AutomationLane::new(target);
        lane.points = l.all("point").map(read_point).collect::<Result<_, _>>()?;
        if moved {
            lane.points.iter_mut().for_each(|p| p.value = kick::old::pitch_at(p.value));
        }
        lane.sort();
        track.automation.push(lane);
    }
    Ok(track)
}

/// A clip's note layer, as `layer_element` wrote it.
fn read_layer(l: &Element, ids: &mut Ids) -> Result<crate::model::note_ops::NoteLayer, String> {
    let kind = l.req("kind")?;
    let d = crate::model::note_ops::LayerSettings::default();
    Ok(crate::model::note_ops::NoteLayer {
        id: ids.read(l)?,
        kind: crate::model::note_ops::LayerKind::from_key(kind).ok_or_else(|| format!("Unknown note layer {kind}"))?,
        start: l.parse("start")?,
        end: l.parse("end")?,
        grid: l.parse_or("grid", 0.25)?,
        enabled: l.parse_or("enabled", true)?,
        settings: crate::model::note_ops::LayerSettings {
            strength: l.parse_or("strength", 1.0)?,
            ends: l.parse_or("ends", false)?,
            pattern: l.get("pattern").and_then(crate::model::note_ops::Pattern::from_key).unwrap_or_default(),
            accent: l.parse_or("accent", d.accent)?,
            direction: l.get("direction").and_then(crate::model::note_ops::Direction::from_key).unwrap_or_default(),
            octaves: l.parse_or("octaves", 1)?,
            gate: l.parse_or("gate", 1.0)?,
            gap: l.parse_or("gap", 0.0)?,
            glide: l.parse_or("glide", d.glide)?,
            spread: l.parse_or("spread", d.spread)?,
            ramp: l.parse_or("ramp", d.ramp)?,
            velocity: l.parse_or("velocity", d.velocity)?,
            pan: l.parse_or("pan", d.pan)?,
            pressure: l.parse_or("pressure", d.pressure)?,
            timbre: l.parse_or("timbre", d.timbre)?,
            seed: l.parse_or("seed", 0)?,
        },
    })
}

pub fn read_document(root: &Element) -> Result<(Project, Selection), String> {
    read_document_with(root, &mut |_| None)
}

fn read_document_with(root: &Element, blobs: &mut dyn FnMut(&str) -> Option<Vec<u8>>) -> Result<(Project, Selection), String> {
    if root.name != "mmsp" {
        return Err("Not an mms project".into());
    }
    let version: u32 = root.parse("version")?;
    if version > VERSION {
        return Err(format!("Project was saved by a newer version of mms (format {version})"));
    }
    let el = root.find("project").ok_or("Missing <project>")?;
    let mut ids = Ids(1);
    let mut project = Project::empty();
    project.tempo = el.parse::<f64>("tempo")?.clamp(1.0, 999.0);
    project.beats_per_bar = el.parse::<u32>("beatsPerBar")?.max(1);
    project.loop_range = (el.parse_or("loopStart", project.loop_range.0)?, el.parse_or("loopEnd", project.loop_range.1)?);
    project.swing = el.parse_or("swing", 0.0f64)?.clamp(0.0, 1.0);
    project.swing_unit = el.parse_or("swingUnit", crate::model::SWING_UNIT)?;
    project.scale = read_scale(el)?;
    for m in el.all("section") {
        project.sections.push(crate::model::Section {
            start: m.parse("start")?,
            beats_per_bar: m.parse::<u32>("beatsPerBar")?.max(1),
            swing: m.parse_or("swing", 0.0f64)?.clamp(0.0, 1.0),
            swing_unit: m.parse_or("swingUnit", crate::model::SWING_UNIT)?,
            scale: read_scale(m)?,
        });
    }
    project.tracks = el
        .nested("tracks", "track")
        .map(|t| read_track(t, &mut ids, blobs))
        .collect::<Result<_, _>>()?;
    if let Some(master) = el.find("master") {
        project.master = read_track(master, &mut ids, blobs)?;
    }
    project.bank = el.nested("bank", "clip").map(|c| read_banked(c, &mut ids)).collect::<Result<_, _>>()?;
    project.slots = el.nested("launcher", "clip").map(|c| read_slot(c, &mut ids)).collect::<Result<_, _>>()?;
    if let Some(launcher) = el.find("launcher") {
        project.slot_rows = launcher.parse_or("rows", MIN_LAUNCHER_ROWS)?.max(MIN_LAUNCHER_ROWS);
    }
    project.settings = read_settings(el.find("settings"))?;
    project.tidy();
    project.reserve_ids(ids.0.max(el.parse_or("nextId", 0)?));
    let selection = read_selection(root.find("selection"))?;
    Ok((project, selection))
}

pub struct Loaded {
    pub project: Project,
    pub selection: Selection,
    pub history: Option<history::Saved>,
}

/// What wrote a file, as its root element says.
const GENERATOR: &str = concat!("mms ", env!("CARGO_PKG_VERSION"));

/// A zip being written, saying first what kind of file it is: what projects and device presets
/// are kept in.
struct Archive<W: Write + Seek>(ZipWriter<W>);

impl<W: Write + Seek> Archive<W> {
    fn new(out: W, mimetype: &str) -> Result<Self, String> {
        let mut archive = Self(ZipWriter::new(out));
        archive.stored("mimetype", mimetype.as_bytes())?;
        Ok(archive)
    }

    /// Starts the entry `name`, to be written next.
    fn start(&mut self, name: &str, method: CompressionMethod) -> Result<(), String> {
        let large = method == CompressionMethod::Stored;
        self.0.start_file(name, SimpleFileOptions::default().compression_method(method).large_file(large)).map_err(|e| e.to_string())
    }

    /// Bytes as they are.
    fn stored(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        self.start(name, CompressionMethod::Stored)?;
        self.0.write_all(bytes).map_err(|e| e.to_string())
    }

    fn deflated(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        self.start(name, CompressionMethod::Deflated)?;
        self.0.write_all(bytes).map_err(|e| e.to_string())
    }

    fn xml(&mut self, name: &str, el: &Element) -> Result<(), String> {
        self.deflated(name, &el.to_xml())
    }

    /// The file at `path` as the media `id`, under the name `extract_media` gives it back.
    fn media(&mut self, id: &str, name: &str, path: &Path) -> Result<(), String> {
        let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.start(&format!("media/{id}/{name}"), CompressionMethod::Stored)?;
        std::io::copy(&mut file, &mut self.0).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(())
    }

    fn finish(self) -> Result<W, String> {
        self.0.finish().map_err(|e| e.to_string())
    }
}

/// Opens an archive, `extension` saying what it should have been for one that isn't.
fn open_archive<R: Read + Seek>(reader: R, extension: &str) -> Result<ZipArchive<R>, String> {
    ZipArchive::new(reader).map_err(|e| format!("Not a valid .{extension} file: {e}"))
}

/// What is in the entry `name`; None when the archive has none.
fn read_bytes<R: Read + Seek>(archive: &mut ZipArchive<R>, name: &str) -> Result<Option<Vec<u8>>, String> {
    let Ok(mut entry) = archive.by_name(name) else { return Ok(None) };
    let mut data = Vec::new();
    entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
    Ok(Some(data))
}

/// The XML of the entry `name`; None when the archive has none.
fn read_xml<R: Read + Seek>(archive: &mut ZipArchive<R>, name: &str) -> Result<Option<Element>, String> {
    let Some(data) = read_bytes(archive, name)? else { return Ok(None) };
    Element::from_xml(&String::from_utf8(data).map_err(|e| e.to_string())?).map(Some)
}

/// Writes the file at `path` whole or not at all: beside it first, then in its place. In the sandbox
/// picking a file doesn't allow another beside it, so there it is written in the temporary folder.
fn replace_file(path: &Path, write: impl FnOnce(std::io::BufWriter<std::fs::File>) -> Result<std::io::BufWriter<std::fs::File>, String>) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = match path.file_name() {
        Some(name) if crate::sandbox::active() => std::env::temp_dir().join(format!("{}-{}.tmp", std::process::id(), name.to_string_lossy())),
        _ => PathBuf::from(tmp),
    };
    let file = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    if let Err(e) = write(std::io::BufWriter::new(file)).and_then(|mut w| w.flush().map_err(|e| e.to_string())) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    crate::platform::move_file(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_archive<W: Write + Seek>(out: W, project: &Project, selection: &Selection, history: Option<&History>, with_media: bool) -> Result<W, String> {
    let mut archive = Archive::new(out, MIMETYPE)?;
    let doc = document(project, selection, true);
    let mut media = std::collections::BTreeMap::new();
    collect_media(&doc, &mut media);
    archive.xml("project.xml", &doc.attr("generator", GENERATOR))?;
    if let Some(history) = history {
        let el = history::to_element(history);
        collect_media(&el, &mut media);
        archive.xml("history.xml", &el)?;
        for (name, state) in history::states(history) {
            archive.deflated(&name, state)?;
        }
    }
    for device in project.tracks.iter().chain(std::iter::once(&project.master)).flat_map(|t| &t.devices) {
        if let Some(state) = device.plugin.as_ref().and_then(|p| p.state.as_ref()) {
            archive.stored(&state_entry(device.id), state)?;
        }
    }
    for (id, fallback) in media.into_iter().filter(|_| with_media) {
        let Some(path) = crate::media_store::resolve(&id) else { continue };
        let name = path.file_name().map_or(fallback, |n| n.to_string_lossy().into_owned());
        archive.media(&id, &name, &path)?;
    }
    archive.finish()
}

#[cfg(test)]
pub fn to_bytes(project: &Project, selection: &Selection, history: Option<&History>) -> Result<Vec<u8>, String> {
    Ok(write_archive(std::io::Cursor::new(Vec::new()), project, selection, history, true)?.into_inner())
}

/// The project file without the media in it, which only opens whole where they are.
pub fn without_media(project: &Project, selection: &Selection, history: &History) -> Result<Vec<u8>, String> {
    Ok(write_archive(std::io::Cursor::new(Vec::new()), project, selection, Some(history), false)?.into_inner())
}

/// Writes the media in an archive out to the media store, but what is known where it is here.
fn extract_media<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Result<(), String> {
    let names: Vec<String> = archive.file_names().filter_map(|n| n.ok()).filter(|n| n.starts_with("media/")).map(|n| n.to_string()).collect();
    for name in names {
        let mut parts = name.splitn(3, '/').skip(1);
        let (Some(id), Some(file)) = (parts.next(), parts.next()) else { continue };
        if file.is_empty() || crate::media_store::resolve(id).is_some() {
            continue;
        }
        let Some(target) = crate::media_store::extract_target(id, file) else { continue };
        let mut entry = archive.by_name(&name).map_err(|e| e.to_string())?;
        let size = entry.size();
        if target.metadata().ok().map(|m| m.len()) != Some(size) {
            if let Some(dir) = target.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            let tmp = target.with_extension("part");
            let mut out = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format!("{}: {e}", tmp.display()))?;
            std::fs::rename(&tmp, &target).map_err(|e| format!("{}: {e}", target.display()))?;
        }
        crate::media_store::adopt(id, &target);
    }
    Ok(())
}

fn read_archive<R: Read + Seek>(reader: R) -> Result<Loaded, String> {
    let mut archive = open_archive(reader, EXTENSION)?;
    extract_media(&mut archive)?;
    let document = read_xml(&mut archive, "project.xml")?.ok_or("Archive has no project.xml")?;
    let (project, selection) = read_document_with(&document, &mut |name| read_bytes(&mut archive, name).ok().flatten())?;
    let history = read_xml(&mut archive, "history.xml")?.map(|el| history::from_element(&el, &mut |name| read_bytes(&mut archive, name).ok().flatten())).transpose()?.flatten();
    Ok(Loaded { project, selection, history })
}

/// The project in an `.mmsp` that is in memory, its media put in the media store.
pub fn from_bytes(bytes: &[u8]) -> Result<Loaded, String> {
    read_archive(std::io::Cursor::new(bytes))
}

pub fn save(project: &Project, selection: &Selection, history: Option<&History>, path: &Path) -> Result<(), String> {
    replace_file(path, |out| write_archive(out, project, selection, history, true))
}

pub fn load(path: &Path) -> Result<Loaded, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    read_archive(std::io::BufReader::new(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_travels_inside_the_project() {
        let dir = std::env::temp_dir().join(format!("mms-embed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("kick.wav");
        let undone = dir.join("snare.wav");
        std::fs::write(&source, b"RIFF fake kick audio").unwrap();
        std::fs::write(&undone, b"RIFF fake snare audio").unwrap();
        let mut project = Project::empty();
        let t = project.add_track("Drums");
        let selection = Selection::default();
        let mut history = History::start(&project, &selection, "Start");
        let snare = project.media_clip(&undone, 0.0, 4.0).unwrap();
        let snare_id = snare.id;
        project.track_mut(t).unwrap().clips.push(snare);
        history.commit(&mut project, &selection, false, Some("Add Snare".into()));
        project.remove_clips(&[snare_id]);
        history.commit(&mut project, &selection, false, Some("Delete Snare".into()));
        let kick = project.media_clip(&source, 4.0, 4.0).unwrap();
        let kick_id = kick.id;
        project.track_mut(t).unwrap().clips.push(kick);
        history.commit(&mut project, &selection, false, Some("Add Kick".into()));
        let path = dir.join("song.mmsp");
        save(&project, &selection, Some(&history), &path).unwrap();

        let ids: Vec<String> = [&source, &undone].iter().map(|p| crate::media_store::id_for(p)).collect();
        std::fs::remove_file(&source).unwrap();
        std::fs::remove_file(&undone).unwrap();
        for id in &ids {
            crate::media_store::adopt(id, &dir.join("elsewhere").join(id));
        }
        let loaded = load(&path).unwrap();
        let clip = loaded.project.clip(kick_id).unwrap();
        let ClipContent::Audio(media) = &clip.content else { panic!() };
        let local = media.path.clone().unwrap();
        assert_ne!(local, source);
        assert_eq!(std::fs::read(&local).unwrap(), b"RIFF fake kick audio");
        assert_eq!(crate::media_store::resolve(&ids[1]).map(|p| std::fs::read(p).unwrap()), Some(b"RIFF fake snare audio".to_vec()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_impulse_response_travels_with_whichever_device_plays_through_it() {
        let dir = std::env::temp_dir().join(format!("mms-impulse-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["Reverb", "Amp"] {
            let source = dir.join(format!("{name}.wav"));
            let bytes = format!("RIFF fake {name} impulse").into_bytes();
            std::fs::write(&source, &bytes).unwrap();
            let mut project = Project::empty();
            let t = project.add_track("Guitar");
            let id = project.new_id();
            let mut device = crate::model::Device::create(name, id).unwrap();
            device.load_impulse(source.clone());
            let params: Vec<f32> = device.params.iter().map(|p| p.value).collect();
            project.track_mut(t).unwrap().devices.push(device);
            let path = dir.join(format!("{name}.mmsp"));
            save(&project, &Selection::default(), None, &path).unwrap();

            let media = crate::media_store::id_for(&source);
            std::fs::remove_file(&source).unwrap();
            crate::media_store::adopt(&media, &dir.join("elsewhere").join(&media));
            let loaded = load(&path).unwrap();
            let device = &loaded.project.tracks.iter().find(|x| x.id == t).unwrap().devices[0];
            let local = device.samples[0].as_ref().unwrap().path.clone().unwrap();
            assert_ne!(local, source);
            assert_eq!(std::fs::read(&local).unwrap(), bytes, "{name}");
            assert!(device.params.iter().zip(&params).all(|(p, was)| (p.value - was).abs() < 1e-4), "{name} still plays through it");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn demo_round_trips() {
        let mut project = Project::demo();
        project.tracks[1].clips[0].name = "Quotes \" & <brackets>".into();
        project.tracks[1].clips[0].reverse_content(1.0, 2.0);
        let layer = project.new_id();
        let settings = crate::model::note_ops::LayerSettings { direction: crate::model::note_ops::Direction::UpDown, octaves: 3, gate: 0.6, gap: -0.125, glide: 0.3, spread: 0.0625, ramp: -0.25, pattern: crate::model::note_ops::Pattern::Shuffle, accent: 0.4, velocity: 0.2, pan: 0.0, pressure: 0.35, timbre: 0.05, seed: 4, ..Default::default() };
        // A clip's own layer, and a take the comp picks over part of it.
        let midi = project.tracks.iter_mut().flat_map(|t| t.clips.iter_mut()).find_map(|c| match &mut c.content {
            ClipContent::Midi(m) => Some(m),
            _ => None,
        });
        let midi = midi.unwrap();
        midi.layers.push(crate::model::note_ops::NoteLayer { enabled: false, settings, ..crate::model::note_ops::NoteLayer::new(layer, crate::model::note_ops::LayerKind::Arpeggiate, 4.0, 12.5, 0.25) });
        midi.takes.push(crate::model::Take { id: 1, notes: vec![crate::model::Note { id: 1, ..crate::model::Note::new(67, 1.0, 0.5, 0.7) }] });
        midi.comp_range(1, 0.0, 2.0);
        let link = crate::model::Uid(project.next_id() + 500);
        project.tracks[1].clips[1].link = Some(link);
        project.tracks[1].clips[2].link = Some(link);
        let video = project.tracks.iter_mut().flat_map(|t| t.clips.iter_mut()).find(|c| c.kind() == ClipKind::Video).unwrap();
        if let ClipContent::Video(media) = &mut video.content {
            media.set_path("/tmp/some file.mp4".into());
            media.gain = 0.5;
            media.picture = crate::model::PictureMode::Flow;
            media.stretch = crate::model::StretchMode::Tonal;
            media.tempo = Some(97.5);
            media.ensure_markers(8.0, 0.5);
            media.add_marker(3.0, 0.5);
            let id = media.slices.cut(2.0, (0.0, 8.0)).unwrap();
            media.slices.reverse(4.0, 6.0, (0.0, 8.0));
            media.slices.set_fades(id, Some(0.25), Some(0.125));
            // Moved, re-pointed and crossfaded, with a gap where one was.
            let left = media.slices.at(1.0).unwrap().id;
            assert!(media.slices.crossfade(left, id, 0.5).is_some());
            let last = media.slices.at(7.0).unwrap().id;
            media.slices.trim_end(last, 7.5);
            media.slices.slip(last, 5.5);
            let copy = media.slices.duplicate(last, 10.0).unwrap();
            media.slices.flip(copy);
        }
        video.fade_in = 1.5;
        video.fade_out = 0.75;
        video.loop_fades = (0.5, 0.125);
        // A sliced animation, played backwards in part and crossfading.
        let mut drawn = project.new_clip(ClipKind::Animation, 0.0, 4.0);
        if let ClipContent::Animation(d) = &mut drawn.content {
            d.add_stroke(0.0, crate::model::Stroke::plain([0, 0, 0, 255], 4.0, vec![[0.25, 0.5]]));
            d.add_stroke(2.0, crate::model::Stroke::plain([0, 0, 0, 255], 4.0, vec![[0.75, 0.5]]));
            let right = d.slices.cut(2.0, (0.0, 4.0)).unwrap();
            let left = d.slices.at(1.0).unwrap().id;
            d.slices.crossfade(left, right, 1.0);
            d.slices.reverse(2.0, 4.0, (0.0, 4.0));
        }
        let visuals = project.tracks.len() - 1;
        project.tracks[visuals].clips.push(drawn);
        let matte = project.tracks[1].id;
        let fx = project.tracks.iter_mut().flat_map(|t| t.devices.iter_mut()).find(|d| d.name == "Transform").unwrap();
        fx.inputs = vec![
            crate::model::VideoInput { clip: "Source".into(), label: "Source".into(), mask: false, optional: false, main: true, source: None },
            crate::model::VideoInput { clip: "Mask".into(), label: "Mask".into(), mask: true, optional: true, main: false, source: Some(matte) },
        ];
        fx.extras = vec![
            crate::model::Extra { name: "text".into(), label: "Text".into(), mode: "multi".into(), text: "two\nlines & <tags>".into(), ..Default::default() },
            crate::model::Extra {
                name: "hue".into(),
                label: "Hue Curves".into(),
                mode: "curves".into(),
                range: (0.0, 6.0),
                curves: vec![crate::model::ExtraCurve { label: "sat".into(), colour: [10, 200, 30], points: vec![(0.0, 1.0), (2.5, 0.25), (6.0, 1.0)] }],
                ..Default::default()
            },
        ];
        project.tracks[1].clips[1].color = Some(Color32::from_rgb(10, 200, 30));
        let synth = project.tracks.iter_mut().flat_map(|t| t.devices.iter_mut()).find(|d| d.name == "Polysynth").unwrap();
        let mut sample = crate::model::MediaRef::default();
        sample.set_path("/tmp/some sample.wav".into());
        synth.samples[2] = Some(sample);
        let bytes = to_bytes(&project, &Selection::default(), None).unwrap();
        let loaded = from_bytes(&bytes).unwrap().project;
        assert_eq!(loaded, project, "everything round-trips");
        assert_eq!(loaded.next_id(), link.0 + 1, "fresh ids start past the saved link");
        let sliced = |p: &Project| p.tracks.iter().flat_map(|t| &t.clips).filter(|c| !c.content.slices().is_empty()).map(|c| (c.kind(), c.content.slices().clone())).collect::<Vec<_>>();
        let kinds: Vec<ClipKind> = sliced(&loaded).iter().map(|s| s.0).collect();
        assert!([ClipKind::Midi, ClipKind::Video, ClipKind::Animation].iter().all(|k| kinds.contains(k)), "sliced clips of every kind saved: {kinds:?}");
        assert!(sliced(&loaded).iter().any(|(_, s)| s.iter().any(|x| x.crossfade > 0.0) && s.iter().any(|x| x.reversed)), "with their crossfades and reversed slices");
    }

    #[test]
    fn animation_clips_keep_their_frames() {
        let mut project = Project::demo();
        let mut clip = project.new_clip(ClipKind::Animation, 4.0, 8.0);
        let ClipContent::Animation(drawing) = &mut clip.content else { unreachable!() };
        drawing.add_stroke(0.0, crate::model::Stroke { color: [20, 30, 40, 255], size: 8.5, points: vec![[0.125, 0.25], [0.5, 0.75]], taper: 0.625, erase: false });
        drawing.add_stroke(0.0, crate::model::Stroke { color: [250, 0, 0, 128], size: 40.0, points: vec![[0.5, 0.5]], taper: 0.0, erase: true });
        drawing.add_stroke(1.5, crate::model::Stroke::plain([0, 0, 255, 255], 2.0, vec![[0.03125, 0.0625], [0.0625, 0.125], [0.125, 0.25]]));
        drawing.set_tween(0.0, true);
        drawing.enable_warp(8.0);
        drawing.add_marker(3.0);
        project.tracks[2].clips.push(clip);
        let loaded = from_bytes(&to_bytes(&project, &Selection::default(), None).unwrap()).unwrap().project;
        assert_eq!(loaded, project);
    }

    #[test]
    fn returns_and_what_is_sent_to_them_round_trip() {
        let mut project = Project::demo();
        let (reverb, delay) = (project.add_return(Some("Reverb".into())), project.add_return(None));
        let send = project.tracks[1].send_mut(reverb).unwrap();
        (send.amount.value, send.pre) = (0.75, true);
        project.track_mut(delay).unwrap().send_mut(reverb).unwrap().amount.value = 0.5;
        project.fit_routing();
        let lane = project.tracks[2].ensure_lane(ParamTarget::Send(delay));
        project.tracks[2].automation[lane].points.push(AutomationPoint::new(3.0, 0.25));
        let at = project.tracks[1].devices[0].add_modulator(crate::model::Modulator::new(4.0));
        project.tracks[1].devices[0].modulators[at].set_amount(ParamTarget::Send(reverb), 0.5);
        let loaded = from_bytes(&to_bytes(&project, &Selection::default(), None).unwrap()).unwrap().project;
        assert_eq!(loaded, project);
        // Only what was set is written.
        let written = document(&project, &Selection::default(), false);
        let sends = |i: usize| written.find("project").unwrap().nested("tracks", "track").nth(i).unwrap().nested("sends", "send").count();
        assert_eq!((sends(1), sends(2)), (1, 0));
    }

    #[test]
    fn old_kind_colors_follow_the_track() {
        let mut project = Project::demo();
        project.tracks[1].clips[0].color = Some(ClipKind::Midi.default_color());
        let loaded = from_bytes(&to_bytes(&project, &Selection::default(), None).unwrap()).unwrap().project;
        assert_eq!(loaded.tracks[1].clips[0].color, None);
    }

    #[test]
    fn archive_starts_with_stored_mimetype() {
        let bytes = to_bytes(&Project::demo(), &Selection::default(), None).unwrap();
        assert_eq!(&bytes[30..38], b"mimetype");
        assert!(bytes.windows(MIMETYPE.len()).any(|w| w == MIMETYPE.as_bytes()));
    }

    #[test]
    fn comped_takes_and_record_settings_round_trip() {
        let mut project = Project::demo();
        project.settings.metronome = true;
        project.settings.comping = false;
        project.settings.count_in = 2;
        project.settings.input_quantize = true;
        project.settings.render_format = "mp3".into();
        project.settings.render_height = 720;
        project.settings.render_fps = 25;
        project.settings.render_loop = true;
        project.settings.render_tail = 0.5;
        project.scale = Some(crate::model::Scale { root: 7, kind: crate::model::ScaleKind::Dorian });
        project.swing = 0.4;
        project.sections = vec![
            crate::model::Section { start: 8.0, beats_per_bar: 3, swing: 0.0, swing_unit: crate::model::SWING_UNIT, scale: None },
            crate::model::Section { start: 14.0, beats_per_bar: 7, swing: 0.25, swing_unit: 0.5, scale: Some(crate::model::Scale { root: 3, kind: crate::model::ScaleKind::Blues }) },
        ];
        for name in ["Quantize", "Key Filter"] {
            let id = project.new_id();
            let mut device = Device::create(name, id).unwrap();
            device.params[0].value = 0.25;
            project.tracks[0].devices.insert(0, device);
        }
        let clip = project.tracks.iter_mut().flat_map(|t| t.clips.iter_mut()).find(|c| matches!(c.content, ClipContent::Midi(_))).unwrap();
        let ClipContent::Midi(midi) = &mut clip.content else { unreachable!() };
        midi.takes = vec![
            crate::model::Take { id: 1, notes: vec![Note::new(60, 0.0, 1.0, 0.7)] },
            crate::model::Take { id: 2, notes: vec![Note::new(62, 0.5, 0.5, 0.9), Note::new(64, 2.0, 1.0, 0.4)] },
        ];
        midi.notes[0].set_slide(0.25, 7.0);
        midi.notes[1].slide = crate::model::ExpressionKind::Pitch.curve(&[(0.0, -0.5), (0.5, 1.25), (1.0, 0.0)]);
        midi.notes[1].slide[2].shape = AutomationShape::Sine;
        midi.notes[1].pressure = crate::model::ExpressionKind::Pressure.curve(&[(0.0, 0.25), (1.0, 0.75)]);
        midi.notes[2].timbre = crate::model::ExpressionKind::Timbre.curve(&[(0.5, 0.875)]);
        midi.notes[2].pan = -0.375;
        midi.comp = vec![
            crate::model::CompSegment { start: 0.0, end: 2.0, take: 1 },
            crate::model::CompSegment { start: 2.0, end: 4.0, take: 2 },
        ];
        let loaded = from_bytes(&to_bytes(&project, &Selection::default(), None).unwrap()).unwrap().project;
        assert_eq!(loaded, project);
    }

    #[test]
    fn the_notes_of_a_clips_files_round_trip() {
        use crate::model::{PitchEdit, PitchEdits, PitchNote};
        let mut project = Project::demo();
        let clip = project.tracks.iter_mut().flat_map(|t| t.clips.iter_mut()).find(|c| matches!(c.content, ClipContent::Audio(_))).unwrap();
        let ClipContent::Audio(m) = &mut clip.content else { unreachable!() };
        let note = |id, start, edit| PitchNote { id, start, end: start + 0.5, pitch: 57.25, edit };
        m.pitch = PitchEdits::from_saved(vec![note(1, 0.102, PitchEdit { shift: 1.75, ..Default::default() }), note(4, 0.75, PitchEdit { drift: 0.0, vibrato: 0.25, formant: -2.0, gain: 3.5, ..Default::default() })]);
        let take = std::path::PathBuf::from("/takes/two.wav");
        m.takes.push(crate::model::AudioTake { id: 3, path: Some(take.clone()), media: Some(crate::media_store::id_for(&take)), shift: 0.0, pitch: PitchEdits::from_saved(vec![note(1, 2.0, PitchEdit::default())]) });
        let loaded = from_bytes(&to_bytes(&project, &Selection::default(), None).unwrap()).unwrap().project;
        let of = |p: &Project| -> Vec<_> { p.tracks.iter().flat_map(|t| &t.clips).filter_map(|c| if let ClipContent::Audio(m) = &c.content { Some((m.pitch.clone(), m.takes.iter().map(|t| t.pitch.clone()).collect::<Vec<_>>())) } else { None }).collect() };
        assert_eq!(of(&loaded), of(&project));
        assert_eq!(of(&loaded).iter().map(|c| c.0.len() + c.1.iter().map(|t| t.len()).sum::<usize>()).sum::<usize>(), 3);
    }

    #[test]
    fn track_inputs_and_audio_takes_round_trip() {
        let mut project = Project::demo();
        project.tracks[0].input = crate::model::TrackInput::Stereo(2);
        project.tracks[0].monitor = crate::model::Monitor::Off;
        project.tracks[1].input = crate::model::TrackInput::System;
        project.tracks[1].monitor = crate::model::Monitor::In;
        project.tracks[2].input = crate::model::TrackInput::Mono(5);
        use crate::model::{AudioSource, Branch, TrackInput};
        let (track, device) = (project.tracks[0].id, project.new_id());
        project.tracks[1].devices.push(Device::create("Drum Machine", device).unwrap());
        let sources = [AudioSource::Track(track), AudioSource::Fader(track), AudioSource::Device(device), AudioSource::Output(Branch { source: device, output: 3 })];
        let mut comp = Device::create("Compressor", project.new_id()).unwrap();
        comp.sidechain = Some(sources[3]);
        project.tracks[2].devices.push(comp);
        // And from its own track.
        let mut ducker = Device::create("Ducker", project.new_id()).unwrap();
        ducker.sidechain = Some(AudioSource::Before(project.tracks[2].id));
        project.tracks[2].devices.push(ducker);
        for source in sources {
            let track = project.add_track("Takes");
            project.track_mut(track).unwrap().input = TrackInput::Source(source);
        }
        let dir = crate::media_store::store_dir().unwrap().join("takes-round-trip");
        std::fs::create_dir_all(&dir).unwrap();
        let (own, take) = (dir.join("Voice.wav"), dir.join("Voice 2.wav"));
        std::fs::write(&own, b"RIFF own").unwrap();
        std::fs::write(&take, b"RIFF take").unwrap();
        let mut clip = project.new_clip(crate::model::ClipKind::Audio, 8.0, 4.0);
        let ClipContent::Audio(m) = &mut clip.content else { unreachable!() };
        m.set_path(own);
        m.takes.push(crate::model::AudioTake { id: 3, path: Some(take.clone()), media: Some(crate::media_store::id_for(&take)), shift: 1.75, pitch: Default::default() });
        m.comp_range(3, 0.5, 2.5);
        project.tracks[3].clips.push(clip);
        let loaded = from_bytes(&to_bytes(&project, &Selection::default(), None).unwrap()).unwrap().project;
        assert_eq!(loaded, project);
        // A take's file is media the project needs, as its clip's own is.
        let media = media_in(&document(&project, &Selection::default(), false));
        assert!(media.contains(&crate::media_store::id_for(&take)), "{media:?}");
    }

    #[test]
    fn save_and_load_from_disk() {
        let dir = std::env::temp_dir().join(format!("mms-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("song.mmsp");
        let project = Project::demo();
        save(&project, &Selection::default(), None, &path).unwrap();
        assert!(!path.with_extension("mmsp.tmp").exists());
        assert_eq!(load(&path).unwrap().project, project);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn plugin_devices_round_trip_with_state() {
        let mut project = Project::demo();
        let id = project.new_id();
        let mut params = vec![Param::new("Cutoff", 20.0, 20000.0, 1000.0, ""), Param::new("Mix", 0.0, 1.0, 0.5, "")];
        params[0].id = 7;
        params[1].id = 9;
        params[1].value = 0.25;
        let source = project.tracks[2].id;
        project.tracks[1].devices.push(Device {
            id,
            samples: Vec::new(),
            sidechain: Some(crate::model::AudioSource::Track(source)),
            inputs: Vec::new(),
            extras: Vec::new(),
            modulators: Vec::new(),
            cycle: None,
            shapes: Vec::new(),
        tuning: None,
            pattern: None,
            kit: None,
            sampler: None,
            script: None,
            branch: None,
            stands_in_for: None,
            spare: Default::default(),
            preset: None,
            folded: true,
            modulators_folded: true,
            name: "Odin2".into(),
            kind: DeviceKind::Instrument,
            enabled: true,
            params,
            plugin: Some(PluginRef {
                format: PluginFormat::Clap,
                id: "com.example.odin".into(),
                path: "/usr/lib/clap/Odin2.clap".into(),
                state: Some(vec![0u8, 1, 2, 255, 128].into()),
            }),
        });
        let lane = project.tracks[1].ensure_lane(ParamTarget::Device { device: id, param: 1 });
        project.tracks[1].automation[lane].points.push(AutomationPoint::new(1.0, 0.5));
        project.tracks[1].automation[lane].points.push(AutomationPoint { shape: AutomationShape::Sine, tension: -0.375, ..AutomationPoint::new(3.0, 0.25) });
        project.tracks[1].automation[lane].points.push(AutomationPoint { shape: AutomationShape::Bezier, handles: [[0.25, 0.5], [0.875, -0.125]], ..AutomationPoint::new(6.0, 0.75) });
        let synth = project.tracks[1].devices[0].id;
        let mut lfo = crate::model::Modulator::new(2.0 / 3.0);
        lfo.points[1].shape = AutomationShape::Sine;
        lfo.set_amount(ParamTarget::Device { device: id, param: 1 }, -0.5);
        lfo.set_amount(ParamTarget::Device { device: synth, param: 0 }, 0.25);
        lfo.set_amount(ParamTarget::Pan, 1.0);
        let timbre = crate::model::Modulator::expression(crate::model::ModSource::Timbre, vec![crate::model::Modulation { target: ParamTarget::Device { device: synth, param: 1 }, amount: -0.3 }]);
        let mut follower = crate::model::Modulator::audio(Some(crate::model::AudioSource::Track(source)), vec![crate::model::Modulation { target: ParamTarget::Volume, amount: 0.4 }]);
        follower.follow.set_band(1);
        follower.follow.set(crate::model::follow::BY, crate::model::follow::HITS);
        follower.follow.params[crate::model::follow::RELEASE].value = 0.123;
        // Kept while something else moves it.
        let mut other = crate::model::Modulator::new(16.0);
        other.follow.from = Some(crate::model::AudioSource::Device(id));
        project.tracks[1].devices[0].modulators = vec![lfo, other, timbre, follower];
        let mut time = Device::create("Time", project.new_id()).unwrap();
        crate::presets::built_in("Time").into_iter().find(|p| p.name == "Tape Stop").unwrap().apply(&mut time);
        time.cycle.as_mut().unwrap().set_length(2.0);
        project.tracks[1].devices.push(time);
        let mut shaper = Device::create("Shaper", project.new_id()).unwrap();
        crate::presets::built_in("Shaper").into_iter().find(|p| p.name == "Everything Moves").unwrap().apply(&mut shaper);
        project.tracks[1].devices.push(shaper);
        // A bass line changed from the one it starts with, its steps past the length kept.
        let mut acid = Device::create("Acid Synth", project.new_id()).unwrap();
        let pattern = acid.pattern.as_mut().unwrap();
        pattern.randomize(11);
        pattern.steps[20] = crate::model::Step::note(50).accented().sliding();
        pattern.steps[3] = crate::model::Step { play: crate::model::pattern::Play::Tie, ..pattern.steps[3] };
        pattern.set_length(12);
        project.tracks[2].devices.push(acid);
        // An arpeggio's steps, each with how hard, how often and how far off it plays.
        let mut arpeggiator = Device::create("Arpeggiator", project.new_id()).unwrap();
        let steps = arpeggiator.pattern.as_mut().unwrap();
        steps.vary(7);
        steps.steps[5] = crate::model::Step { velocity: 200, ratchet: 8, ..crate::model::Step::note(12) };
        steps.set_length(7);
        project.tracks[2].devices.push(arpeggiator);
        // A kit changed from the one it starts with: a pad's sound and place, and a pattern.
        let mut drums = Device::create("Drum Machine", project.new_id()).unwrap();
        let kit = drums.kit.as_mut().unwrap();
        kit.pads[2].name = "Big Snare".into();
        kit.pads[2].note = 52;
        kit.pads[2].choke = 3;
        kit.pads[2].synth[crate::model::drum::PITCH] = 0.123;
        kit.pads[5].source = crate::model::drum_machine::Source::Sample;
        let added = kit.add_pattern(None).unwrap();
        kit.patterns[added].set_line(7, "X.o.x...........xX");
        kit.patterns[added].set_length(18);
        kit.patterns[added].note = 30;
        kit.patterns.remove(0);
        let source = drums.id;
        project.tracks[2].devices.push(drums);
        // A delay on the snare's output alone, ahead of the track's own chain.
        let echo = Device::create("Delay", project.new_id()).unwrap();
        project.tracks[2].insert_in_chain(echo, Some(crate::model::Branch { source, output: 2 }), 0);
        let loaded = from_bytes(&to_bytes(&project, &Selection::default(), None).unwrap()).unwrap().project;
        assert_eq!(loaded, project);
    }

    #[test]
    fn rejects_garbage() {
        assert!(from_bytes(b"not a zip").is_err());
        assert!(read_document(&Element::new("other")).is_err());
    }
}
