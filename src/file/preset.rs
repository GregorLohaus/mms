//! A device preset's file, a `.mmsd`: a zip like a project's, the preset as XML with the samples it
//! plays beside it, so the one file goes anywhere.
//!
//! ```text
//! mimetype             application/x-mms-device-preset
//! preset.xml
//! plugin.state         the state a plugin is in, as it saves itself
//! media/<id>/<name>    each sample, its id made from what is in it
//! ```
//!
//! ```xml
//! <mmsd version="1" generator="mms 0.1.0">
//!   <preset name="Snare" device="Drum Synth" description="A tuned body under a crack of noise.">
//!     <param name="Pitch" value="190"/>               a number in its own units
//!     <param name="Noise Filter" value="High-pass"/>  a choice by its label
//!     <sample slot="0" media="…" file="hit.wav"/>     in the slot of the device that plays it
//!     <cycle …/> <tuning …/> <pattern …/>             as a project's device has them
//!     <plugin format="vst3" id="…"/> <extra …/>       the plugin it is for, whose parameters are in
//!                                                     its state, and an OFX plugin's other settings
//!     <kit>                                           a drum machine's pads, each its whole sound
//!       <pad name="Kick" note="36" source="kick" choke="0" preset="House"><param …/></pad>
//!       <drumPattern …/>
//!     </kit>
//!     <sampler>…</sampler>                            a Sampler's zones (see `file::sampler`), the
//!                                                     first playing the sample in slot 0 and so on
//!     <expressions>                                   what each note's expressions move of its own
//!       <target source="pressure" param="Breath" amount="0.25"/>
//!     </expressions>
//!     <follower>                                      a sound moving its own parameters
//!       <follow><param name="High Cut" value="150"/></follow>
//!       <target param="Scale" amount="0.2"/>
//!     </follower>
//!   </preset>
//! </mmsd>
//! ```
//!
//! Values are in the parameters' own units where a project's are shares of their ranges: a preset
//! sounds the same once a range has changed or a choice has been added. A pad's `preset` only says
//! where its sound came from.

use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::xml::Element;
use super::{Archive, GENERATOR};
use crate::model::{ModSource, PluginFormat};
use crate::model::drum_machine::{CHOKES, Kit, PADS, PATTERNS, Pad, Source};
use crate::presets::{Expression, Follower, Preset, Sample};

pub const EXTENSION: &str = "mmsd";
const MIMETYPE: &str = "application/x-mms-device-preset";
const VERSION: u32 = 1;
const STATE: &str = "plugin.state";

fn param_element(name: &str, value: &str) -> Element {
    Element::new("param").attr("name", name).attr("value", value)
}

fn read_param(el: &Element) -> Result<(&str, &str), String> {
    Ok((el.req("name")?, el.req("value")?))
}

fn sample_element(slot: usize, sample: &Sample) -> Element {
    let el = Element::new("sample").attr("slot", slot);
    match &sample.id {
        Some(id) => el.attr("media", id).attr("file", sample.name()),
        // One that wasn't there to be kept, by where it was.
        None => el.attr("file", sample.file.display()),
    }
}

fn kit_element(kit: &Kit) -> Element {
    Element::new("kit")
        .children(kit.pads.iter().map(|pad| {
            Element::new("pad")
                .attr("name", &pad.name)
                .attr("note", pad.note)
                .attr("source", pad.source.key())
                .attr("choke", pad.choke)
                .attr_opt("preset", pad.preset.as_deref())
                .children(pad.params(pad.source).iter().map(|p| param_element(&p.name, &p.written())))
        }))
        .children(kit.patterns.iter().map(super::drum_pattern_element))
}

fn read_pad(el: &Element) -> Result<Pad, String> {
    let source = el.get("source").and_then(Source::from_key).ok_or("a pad plays synth, kick or sample")?;
    let mut pad = Pad::new(el.get("name").unwrap_or_default(), el.parse::<u8>("note")?.min(127), source);
    pad.choke = el.parse_or("choke", 0u8)?.min(CHOKES.len() as u8 - 1);
    pad.preset = el.get("preset").map(str::to_string);
    let written = el.all("param").map(read_param).collect::<Result<Vec<_>, _>>()?;
    let mut params = pad.params(source);
    if source == Source::Kick
        && let Some(kick) = crate::model::kick::old::from_written(&written)
    {
        pad.set_params(source, &kick);
        return Ok(pad);
    }
    for (name, value) in written {
        if let Some(param) = params.iter_mut().find(|x| x.name == name) {
            param.value = param.read(value).unwrap_or(param.default);
        }
    }
    pad.set_params(source, &params);
    Ok(pad)
}

fn read_kit(el: &Element) -> Result<Kit, String> {
    let pads = el.all("pad").map(read_pad).collect::<Result<Vec<_>, _>>()?;
    if pads.len() != PADS {
        return Err(format!("a kit has {PADS} pads, not {}", pads.len()));
    }
    Ok(Kit { pads, patterns: el.all("drumPattern").take(PATTERNS).map(super::read_drum_pattern).collect::<Result<_, _>>()? })
}

fn read_expression(el: &Element) -> Result<Expression, String> {
    let source = el.req("source")?;
    Ok(Expression {
        source: ModSource::from_key(source).filter(|s| s.per_note()).ok_or_else(|| format!("{source} is not a note's pressure, timbre or pitch"))?,
        param: el.req("param")?.to_string(),
        amount: el.parse::<f32>("amount")?.clamp(-1.0, 1.0),
    })
}

fn follower_element(f: &Follower) -> Element {
    Element::new("follower").child(super::follow_element(&f.follow)).children(f.targets.iter().map(|(param, amount)| Element::new("target").attr("param", param).attr("amount", amount)))
}

fn read_follower(el: &Element) -> Result<Follower, String> {
    let targets = el.all("target").map(|t| Ok((t.req("param")?.to_string(), t.parse::<f32>("amount")?.clamp(-1.0, 1.0)))).collect::<Result<_, String>>()?;
    Ok(Follower { follow: super::read_follow(el)?, targets })
}

fn to_element(preset: &Preset) -> Element {
    let el = Element::new("preset")
        .attr("name", &preset.name)
        .attr("device", &preset.device)
        .attr_opt("description", Some(&preset.description).filter(|d| !d.is_empty()))
        .children(preset.plugin.iter().map(|(format, id)| Element::new("plugin").attr("format", format.key()).attr("id", id)))
        .children(preset.params.iter().map(|(name, value)| param_element(name, value)))
        .children(preset.extras.iter().map(super::extra_element))
        .children(preset.samples.iter().map(|(slot, sample)| sample_element(*slot, sample)))
        .children(preset.cycle.iter().map(super::cycle_element))
        .children(super::shape_elements(&preset.shapes))
        .children(preset.tuning.iter().map(super::tuning_element))
        .children(preset.pattern.iter().map(super::pattern_element))
        .children(preset.script.iter().map(super::script_element))
        .children(preset.kit.iter().map(kit_element))
        .children(preset.sampler.iter().map(|s| super::sampler::element(s, |el, _| el)))
        .children(preset.expressions.iter().map(|all| {
            Element::new("expressions").children(all.iter().map(|e| Element::new("target").attr("source", e.source.key()).attr("param", &e.param).attr("amount", e.amount)))
        }))
        .children(preset.followers.iter().map(follower_element));
    Element::new("mmsd").attr("version", VERSION).attr("generator", GENERATOR).child(el)
}

fn from_element(root: &Element) -> Result<Preset, String> {
    if root.name != "mmsd" {
        return Err("Not a device preset".into());
    }
    let version: u32 = root.parse("version")?;
    if version > VERSION {
        return Err(format!("Preset was saved by a newer version of mms (format {version})"));
    }
    let el = root.find("preset").ok_or("Missing <preset>")?;
    Ok(Preset {
        name: el.req("name")?.to_string(),
        device: el.req("device")?.to_string(),
        plugin: el.find("plugin").map(|p| Ok::<_, String>((PluginFormat::from_key(p.req("format")?).ok_or("a plugin of no format known")?, p.req("id")?.to_string()))).transpose()?,
        state: None,
        origin: None,
        group: String::new(),
        extras: el.all("extra").map(super::read_extra).collect::<Result<_, _>>()?,
        description: el.get("description").unwrap_or_default().to_string(),
        params: {
            let written = el.all("param").map(read_param).collect::<Result<Vec<_>, _>>()?;
            let kick = (el.get("device") == Some("Kick Synth")).then(|| crate::model::kick::old::from_written(&written)).flatten();
            match kick {
                Some(kick) => kick.iter().map(|p| (p.name.clone(), p.written())).collect(),
                None => written.into_iter().map(|(name, value)| (name.to_string(), value.to_string())).collect(),
            }
        },
        samples: el.all("sample").map(|s| Ok((s.parse("slot")?, Sample { id: s.get("media").map(str::to_string), file: PathBuf::from(s.req("file")?) }))).collect::<Result<_, String>>()?,
        cycle: el.find("cycle").map(super::read_cycle).transpose()?,
        shapes: {
            let mut shapes = Vec::new();
            for (part, shape) in super::read_shapes(el)? {
                if shapes.is_empty() {
                    shapes = crate::model::shaper::starters();
                }
                shapes[part as usize] = shape;
            }
            shapes
        },
        tuning: el.find("tuning").and_then(super::read_tuning),
        pattern: el.find("pattern").map(super::read_pattern).transpose()?,
        script: el.find("script").zip(crate::script::Language::of(el.req("device")?)).map(|(s, language)| super::read_script(s, language)).transpose()?,
        kit: el.find("kit").map(read_kit).transpose()?,
        sampler: el.find("sampler").map(|s| super::sampler::read(s, |_| None)).transpose()?,
        expressions: el.find("expressions").map(|all| all.all("target").map(read_expression).collect::<Result<Vec<_>, _>>()).transpose()?.map(crate::presets::in_order),
        followers: el.all("follower").map(read_follower).collect::<Result<_, _>>()?,
        path: None,
        built_in: None,
    })
}

/// Writes a preset as `Preset::capture` made it, its samples taken from where they are.
pub fn write<W: Write + Seek>(out: W, preset: &Preset) -> Result<W, String> {
    let mut archive = Archive::new(out, MIMETYPE)?;
    archive.xml("preset.xml", &to_element(preset))?;
    if let Some(state) = &preset.state {
        archive.deflated(STATE, state)?;
    }
    let mut kept = std::collections::HashSet::new();
    for (_, sample) in &preset.samples {
        if let Some(id) = sample.id.as_ref().filter(|id| kept.insert(*id)) {
            archive.media(id, &sample.name(), &sample.file)?;
        }
    }
    archive.finish()
}

/// Reads a preset, leaving its samples and its plugin's state in the file.
pub fn read<R: Read + Seek>(reader: R) -> Result<Preset, String> {
    let mut archive = super::open_archive(reader, EXTENSION)?;
    from_element(&super::read_xml(&mut archive, "preset.xml")?.ok_or("Archive has no preset.xml")?)
}

/// Writes the samples in a preset's file out to the media store, for the media to read as files,
/// but those there already.
pub fn extract_samples<R: Read + Seek>(reader: R) -> Result<(), String> {
    super::extract_media(&mut super::open_archive(reader, EXTENSION)?)
}

pub fn save(preset: &Preset, path: &Path) -> Result<(), String> {
    super::replace_file(path, |out| write(out, preset))
}

pub fn load(path: &Path) -> Result<Preset, String> {
    let preset = read(open(path)?)?;
    Ok(Preset { path: Some(path.to_path_buf()), ..preset })
}

/// The state the plugin is in, in the preset at `path`.
pub fn load_state(path: &Path) -> Result<Option<Arc<[u8]>>, String> {
    let mut archive = super::open_archive(open(path)?, EXTENSION)?;
    Ok(super::read_bytes(&mut archive, STATE)?.map(Into::into))
}

pub fn open(path: &Path) -> Result<std::io::BufReader<std::fs::File>, String> {
    std::fs::File::open(path).map(std::io::BufReader::new).map_err(|e| format!("{}: {e}", path.display()))
}
