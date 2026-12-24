use std::fmt::Write;
use std::path::PathBuf;

use eframe::egui::{self, ViewportCommand};

use super::App;
use crate::control::split;
use crate::model::{ClipContent, Device, PluginFormat, Uid, View};
use crate::ui::multiplayer::Replacement;

pub enum Reply {
    Now(String),
    Screenshot(PathBuf),
    Input(Vec<(egui::Modifiers, Vec<egui::Event>)>),
}

fn modifiers(args: &[String]) -> egui::Modifiers {
    let mut m = egui::Modifiers::NONE;
    for a in args {
        match a.as_str() {
            "shift" => m.shift = true,
            "ctrl" => {
                m.ctrl = true;
                m.command = true;
            }
            "cmd" => {
                m.command = true;
                m.mac_cmd = cfg!(target_os = "macos");
            }
            "alt" => m.alt = true,
            _ => {}
        }
    }
    m
}

fn pointer(pos: egui::Pos2, button: egui::PointerButton, pressed: bool, m: egui::Modifiers) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: m,
    }
}

const HELP: &str = "\
ping
help
state
play | pause | stop | seek <beat> | tempo <bpm> | scale <root> <scale>|none | swing <percent> [1/8|1/16|...] | time-signature <beats> | loop on|off [start end]
view <layout name|index>
layout [add [name] | remove <layout> | rename <name> | place <panel> left|right|bottom|center|window|off [x y] | size left|right|bottom <px> | share <panel> <weight>]
clips
notes <clip>   (the drawn notes: take 0)
played <clip>   (what the clip plays, in song beats: its comp through its slices and layers, repeated by its loop)
notes-edit <clip> quantize|arpeggiate|legato [grid beats]
note-expression <clip> <note> pitch|pressure|timbre off | <fraction:value[:shape]>...  | note-lane [velocity|pan]
note-slide <clip> <note> off | <knee 0..1> <semitones> | <fraction:semitones>...  | note-pan <clip> <note> <-1..1>
note-cut <clip> <note> <beat>   (cuts a drawn note in two at a beat of the content; gives the new part's id)
note-curve pitch|pressure|timbre   (the curve drawn and edited over the notes) | show-expression on|off | expression-edit on|off | fold [on|off]   (the piano roll shows only the instrument's named notes, else the scale's, and the notes there are)
note-layer <clip> [add quantize|arpeggiate|legato|slide|strum|humanize <start> <end> [grid] | move <i> <start> <end> | toggle|remove <i> | order <i> <to> | apply <i> [start end] | set <i> grid|strength|ends|pattern|accent|direction|octaves|gate|gap|glide|spread|ramp|velocity|pan|pressure|timbre|seed <value>]   (pattern: grid|triplets|swing|shuffle|dotted|push; accent: how far quantized velocities follow the pattern's accents, 0 to 1; ramp: how much louder the last note of a strum comes than the first, -0.5 to 0.5) | show-layers on|off
select-clips <clip>...
clip-range <clip> copy <start> <end> | cut <start> <end> [sliced] | paste <at> [sliced] | duplicate <start> <end> [sliced]   (a range of the clip's content: copied as written and as slices; cut is copied and deleted, sliced as a gap between slices, what they play staying as it is; pasted as notes or frames over what is there, or sliced with material of its own; duplicated right after itself, sliced as linked copies)
clip-slice <clip> [list] | cut <beat> | remove|reverse <slice> | move <slice> <start> | trim <slice> start|end <beat> | meet <left> <right> <beat> | slip <slice> <source> | duplicate <slice> <start> | join <slice>... | crossfade <left> <right> <length> | fade <slice> in|out <length> | copy <slice>... | paste <start> | reverse-range <start> <end> | clear   (the parts of the original a clip is made of; beats of its content, the source in the original's)
link-clips <clip>... | unlink-clips <clip>... | link-identical <track>
open-clip <clip>
add-clip <track> midi|audio|video|animation <start> <length>
bank | bank-place <entry> <track|new> <beat> | bank-remove <entry>...
launcher | launcher-set <track> <row> <entry> | launcher-clear <track> <row> | launcher-move <track> <row> <to track> <to row> [copy] | launcher-rows [add|remove]   (the Clip Launcher's slots, filled from the clip bank; rows from 0)
launch <track> <row> [toggle] | launch-row <row> | launcher-stop <track>|all | launcher-fold <group> [on|off] | launcher-keys [on|off] | launcher-quantize [off|beat|bar|2bars|4bars]   (playing them: a group's column launches and stops its tracks')
paint <clip> [stroke <beat> <#rrggbbaa> <size px of 1080> [taper=0..1] [erase] <x,y>... (0..1 of the frame) | delete <beat> | tween <beat> on|off]   (an animation clip's frames)
brush [tool brush|eraser|line | color <#rrggbbaa> | size <px> | smoothing <0..1> | taper <0..1> | backdrop paper|song | song-opacity <0..1>]   (the Paint panel's brush)
set-media <clip> <path>
tab editor|devices|automation|<any view>
tabbed-panel [list | add <name> <view>... | tabs <name> <view>... | rename <name> <new> | remove <name>]
automation <track|master>
show-automation on|off
expand-automation [on|off]   (opens or closes the lanes of every track that has some, the master's too, as A in the arranger; without on|off, opens them unless they all are open and shown)
automation-lane <track|master> volume|pan|send <return>|<device> <param index>
automation-point <track|master> <lane> add <beat> <value> | set <index> [beat=] [value=] [shape=] [tension=] [handles=t1,v1,t2,v2] | remove <index>
group <track>... | ungroup <group> | move-to-group <track> <group|none> | collapse <group> [on|off]
render <path.mp4|mov|wav|mp3|flac> [song|loop] | render-status | render-cancel
select <track>
duplicate-track <track>...
add-track [name] | add-return [name] | remove-track <track>   (a return takes what others send to it through its audio effects, and no clips; removing one takes what is sent to it away too, as one step)
send <track> <return> [<dB>|off] [pre|post]   (how much of a track goes to a return, before or after its fader, both by index; without more, says how much. A track sends to none that sends back to it)
plugins
rescan-plugins
add-plugin <track> <plugin index|name> [clap|vst3|au]
add-device <track> <builtin name> [output <device> <output from 1>]   (with output: an audio effect at the end of the parallel chain on that output)
device-chain <device> main|<source device> <output> [position from 1]   (moves an audio effect into a parallel chain on an output, or into the track's chain)
outputs <device> [<output> open|close]   (a multi-output device's outputs and their parallel chains; open shows that output's chain in the device panel in place of any other of the device's, close folds it)
remove-device <device>
select-devices [<device>...]   (picks devices on one track, as clicking and Shift-clicking them in the device panel does; with none, none)
copy-devices | cut-devices   (the devices picked, with their parallel chains, parameters, plugin states, samples and modulators; gives their names)
paste-devices <track> [after <device>]   (copies of the devices last copied, with ids of their own, each after the device given or the one pasted there before it where its kind fits, else at the end of its kind; gives the ids of the copies, which are then picked)
device-enable <device> on|off
device-fold <device> [device|modulators on|off]   (folds a device in the device panel to its name, its outputs and their chains with it, or its modulators to a strip, as steps of the undo history; without more, says which are folded)
ofx-hosts | ofx-restart <device>
sidechain <device> [none | from <source>]   (a device's key input, of another track; without more, says which)
track-invert <track> [on|off]   (the track's output inverted, after its fader; toggles without on|off)
track-arm <track> [on|off]   (armed to record; toggles without on|off)
track-input <track> [none|<channel>|<channel>+<next>|system|from <source>]   (what the track records and monitors: a channel of the input device from 1, a pair, what the computer plays, or another track's sound; without more, says which)
audio-sources [<track>]   (every <source> there is, or those that track can have for its input: its key, then the names leading to it, either of which says it. A track by name or index, \"After Fader\" or a device on it, an output of that, a device in the chain on that…, as from Drums \"Drum Machine\" Kick Reverb; a track alone is what comes out of its devices)
track-monitor <track> [auto|in|off]   (when the input is heard through the track: auto while armed unless the song plays without recording)
audio-inputs   (the input device, its channels, and what a track's input can be here)
track-process <track> own|shared | plugin-process <device> own|shared (every instance of that plugin) | plugin-reload <device>
editor <device> open|close
params <device> [filter]
pattern <device> [list] | length <1-32> | step <i> <note C1|36> [accent] [slide] | step <i> rest|tie | accent|slide <i> on|off | clear | random [seed] | shift <steps> | double | transpose <semitones>   (the Acid Synth's step sequence; steps count from 0)
pattern <device> step <i> note|rest|tie | velocity <i> <1-200> | ratchet <i> <1-8> | semitones <i> <-24..24>   (the Arpeggiator's steps: how hard in percent of the key, how often, how far from it; list, length, clear, random, shift and double as above)
sampler <device> [list] | zones | slices | add <path>... [on <key>] | import <path.sfz|folder> | zone <id> [<setting>=<value>...] | duplicate|remove <id>... | clear | slice <path> | cut hits|equal|hand [<seconds>...] | sensitivity <0..1> | parts <1-128> | first <key> | whole on|off   (the Sampler's zones and the loop it slices; files are gone through in the background, list saying when they are in; a zone's settings are root, keys=C2,E3, keyFade, velocities=1,80, velocityFade, tune, track, gain, pan, start, end, loop=off|forward|ping-pong|until-release, loopStart, loopEnd, loopFade (times in seconds of the file), robin, choke, play=held|whole|release, and sample=<path>; without a value one goes back to what a new zone has)
kit <device> [list] | pad <1-16> name <text> | note <C1|36> | editor open|close | source synth|kick|sample | choke <0-4> | set <param name> <value> | preset <name> | sample <path> | pattern add | pattern <n> [list] | note <note> | length <1-64> | line <pad> <.oxX...> | step <pad> <step from 1> <.|o|x|X> | clear | double | duplicate | remove | play | stop   (the Drum Machine's pads and patterns; up to 16 patterns; play holds the pattern's note live on its track, its editor open)
preset <device> [list] | load <name> | next | previous | save <name> | delete <name>   (a built-in device's presets: built in, or yours in presets/devices/ of the config folder; list marks the one it is on with *, and says when it is changed from it; next and previous step through them round the ends)
set-param <device> <param index> <0..1>
param-value <track> volume|pan|send <return>|<device> <param index> [beat]   (where automation and modulators have it)
modulators <device>
cycle <device> [length <1/4|1 bar|...> | preset normal|reverse|half speed|tape stop|stutter|freeze | point add <beat> <value 0..1> | point remove <i>]   (the Time device's map: 0.5 is the cycle's start, 1 its end, 0 the cycle before's start)
set-input <device> <input> [none|<track>] | inputs <device>   (the tracks whose pictures a plugin takes in, a Mask is made of, its input Matte, or a Displace moves its picture by, its input Map; inputs lists them by their names)
handles <device> [off]   (a Mask's or a Transform's handles over the picture in the Preview)
path <mask> [list] | add <point it comes after> <x> <y> [curve 0-100] | move <point> <x> <y> [curve] | remove <point>   (a Mask's path of 3 to 16 points; points count from 1, x and y are % of half the picture from the mask's middle, across and up)
key-pick <device> [off]   (the next click on its track's picture in the Preview picks a Chroma Key's colour)
modulator <device> add [length] | <i> remove | <i> length <1/16|1/4T|2 bars|beats> | <i> source cycle|audio|pressure|timbre|pitch | <i> sound none|from <source> | <i> band all|low|mid|high | <i> set <low cut|high cut|follow|gain|threshold|range|attack|hold|release|smooth> <value> | <i> map|unmap volume|pan|send <return>|<device> <param index> [amount -1..1] | <i> mapping on|off | <i> point add <beat> <value> | <i> point set <j> [beat=] [value=] [shape=] [tension=] | <i> point remove <j>
undo | redo
projects | project <n> | close-project [discard]   (new and open make tabs)
session [host <password> | join <code> <password> | leave | kick <person> | find <person>]   (editing a project together: alone it tells how it goes, who is in it and where they are; find goes there; host gives the code others join with; leaving one's own ends it)
missing-plugins | replace-plugin <device> <built-in device|plugin name|none> | keep-replacement <device>   (what plays in place of a plugin where that isn't installed; kept, it takes its place for everyone)
show-multiplayer [off]
report [message]   (opens the box that tells those who make mms what went wrong, or in a dev build a Claude Code session, the message written in it)
settings | show-settings [off] | show-audio [off] | keyboard-midi [on|off]
theme [name] | waveform-colors track|spectrum|loudness
settings-root add|remove <path>
top-bar [<item> on|off]
settings-set autoplay|volume|audio-export|video-quality|auto-stretch|device-params|clip-opacity (percent)|oversampling|render-oversampling (off|2x|4x)|name|relay|audio-input (a device's name, or auto)|metronome|comping|count-in|input-quantize|render-format|render-height|render-fps|render-tail <value>
show-render [off]
plugin-folders | plugin-folder add|remove <path>
clip-view clip|timeline
bounce
probes-offline [seconds]
kick-sample <track> <path>
synth-table <track> <osc> basic|pulse|harmonic|formant|sync|fm|sample
synth-editor <track> [close]
synth-sample <track> <osc> <path>
fm-algorithm <device> [<1-32>]   (joins an FM Synth's operators as that algorithm of a DX7 has them; without a number, says which it is)
fm-voice <device> <voice from 1>|list <path.syx>   (sets an FM Synth as a voice of a DX7's .syx file, or lists the file's)
impulse <device> <path>   (the response a Reverb or an Amp's cabinet plays)
hints [on|off] | keys | bind <action> <combo> | unbind-reset [action] | capture <action>
browse [dir]
preview-file <path> | preview-info | preview-stop [close]
import-file <track|new> <beat> <path>
export-clip <clip> <dir> | exports | status
stretch <clip> off|repitch|beats|stretch|tonal
clip-tempo <clip> <bpm>|song|off   (stretch the whole file from that tempo, from the one found in it, or not at all)
stretch-clip <clip> <length>   (stretch an audio, video or animation clip from its start to a length in beats)
picture <clip> hold|blend|flow | flow <clip>
transients <clip> | markers <clip>   (an animation's markers go from beats of the clip to beats of its drawing)
beatgrid <clip> | warp-grid <clip>
record [on|off] | midi-inputs | midi-input <name> on|off   (record: notes into the selected track, and every armed track with an input records it into an audio clip)
midi-send on <pitch> [vel 1-127] | off <pitch> | cc <n> <value> | bend <0-16383> | raw <hex bytes>
mpe [on|off]   (MIDI input: per-note expression on member channels)
takes <clip> | comp <clip> <take> <start> <end>   (MIDI and audio clips; take 0 is the drawn notes or the clip's own file; start and end in beats of its content)
sections | section-add <beat> | section-remove <start> | section-move <from> <to> | section-set <beat> scale|swing|time-signature <value>
clip-loop <clip> [<start> <end> | off]
quantize <clip> [strength 0..1]
marker-add <clip> <beat> | marker-move <clip> <marker> <beat> | marker-remove <clip> <marker>   (audio, video and animation clips)
snap Off|1/1|1/2|1/4|1/8|1/16|1/32 (add D for dotted, T for triplet: 1/8T) | finer | coarser
history [entry]   (in a shared project, others' steps come among one's own, unnumbered, as - <label> (<n> ops) by <name>: only one's own are gone to)
history-jump <n>
tool pointer|time|pen|erase|slice
select-time <start> <end> <track>... | select-lane-time <start> <end> <track|master> <lane> [<track|master> <lane>...]
copy | cut | paste [beat]   (a time selection on lanes copies automation; delete-time and duplicate-time work on it too)
delete-time | duplicate-time
join   (the clips in the time selection, on each of its tracks, into one clip of exactly that range; audio and video get a slice where each clip sat; where none of the tracks has a clip there, an empty MIDI clip of the range on each)
split
slice <clip> <beat>
history-verify
new | open <path> | save [path]
screenshot <path.png>
window-size <width> <height>
move <x> <y>
click <x> <y> [right] [double] [shift|ctrl|alt]
drag <x1> <y1> <x2> <y2> [steps] [middle|right] [shift|ctrl|alt]
scroll <x> <y> <dx> <dy> [shift|ctrl|alt]
key <name> [shift|ctrl|alt]
quit";

/// Sets a point's `key=value` fields: beat, value, shape, tension and handles.
fn edit_point(point: &mut crate::model::AutomationPoint, fields: &[String]) -> Result<(), String> {
    for field in fields {
        let (key, value) = field.split_once('=').ok_or_else(|| format!("expected key=value, got {field}"))?;
        let number = |v: &str| v.parse::<f32>().map_err(|_| format!("invalid {key} {v}"));
        match key {
            "beat" => point.beat = (number(value)? as f64).max(0.0),
            "value" => point.value = number(value)?.clamp(0.0, 1.0),
            "tension" => point.tension = number(value)?.clamp(-1.0, 1.0),
            "shape" => point.shape = crate::model::AutomationShape::from_key(value).ok_or_else(|| format!("unknown shape {value}"))?,
            "handles" => {
                let v: Vec<f32> = value.split(',').map(number).collect::<Result<_, _>>()?;
                let [t1, v1, t2, v2] = v[..] else { return Err("handles needs t1,v1,t2,v2".into()) };
                point.handles = [[t1.clamp(0.0, 1.0), v1], [t2.clamp(0.0, 1.0), v2]];
            }
            _ => return Err(format!("unknown field {key}")),
        }
    }
    Ok(())
}

fn point_line(j: usize, p: &crate::model::AutomationPoint) -> String {
    let handles = if p.shape == crate::model::AutomationShape::Bezier { format!(" handles={}", p.handles.iter().flatten().map(|v| format!("{v:.3}")).collect::<Vec<_>>().join(",")) } else { String::new() };
    format!("  {j} beat={:.3} value={:.3} shape={} tension={:.2}{handles}", p.beat, p.value, p.shape.key(), p.tension)
}

/// What a track sends, for its line in the state: each return it sends anything to, by index.
fn sends(track: &crate::model::Track, project: &crate::model::Project) -> String {
    let sent = track.sends.iter().filter(|s| !s.untouched());
    let sent: Vec<String> = sent.filter_map(|s| Some(format!("{} {}", project.track_index(s.to)?, describe_send(s)))).collect();
    if sent.is_empty() { String::new() } else { format!(" sends=[{}]", sent.join(", ")) }
}

fn describe_send(send: &crate::model::TrackSend) -> String {
    format!("{} {}", send.amount.format(send.amount.value), if send.pre { "pre" } else { "post" })
}

/// Where sound is taken from: its key, and the `names` leading to it as they are said.
fn source_text(source: crate::model::AudioSource, names: &[String]) -> String {
    let said = names.iter().map(|n| if n.contains(char::is_whitespace) { format!("\"{n}\"") } else { n.clone() });
    std::iter::once(source.key()).chain(said).collect::<Vec<_>>().join(" ")
}

fn ok(text: impl Into<String>) -> Reply {
    let text = text.into();
    Reply::Now(if text.is_empty() { "ok".into() } else { format!("ok\n{text}") })
}

/// Why a parameter takes no automation lane or modulator.
fn fixed(target: crate::model::ParamTarget) -> String {
    match target {
        crate::model::ParamTarget::Send(_) => NO_SEND.into(),
        _ => "the lookahead sets how late the device is, so it can't be automated or modulated".into(),
    }
}

/// Why a track has no send for a return.
const NO_SEND: &str = "what that track sends there would come back to it";

/// Why a device can't go in a parallel chain of `chain`.
fn nested(chain: crate::model::ChainKind) -> String {
    match chain {
        crate::model::ChainKind::Instruments => "an instrument layer's chain takes instruments and audio effects, none with outputs of their own".into(),
        _ => "a parallel chain takes audio effects, none with outputs of their own".into(),
    }
}

fn err(text: impl std::fmt::Display) -> Reply {
    Reply::Now(format!("error {text}"))
}

fn arg<T: std::str::FromStr>(args: &[String], i: usize, what: &str) -> Result<T, String> {
    args.get(i)
        .ok_or_else(|| format!("missing {what}"))?
        .parse()
        .map_err(|_| format!("invalid {what}: {}", args[i]))
}

impl App {
    fn track_index(&self, args: &[String], i: usize) -> Result<usize, String> {
        let index: usize = arg(args, i, "track index")?;
        if index < self.project.tracks.len() {
            Ok(index)
        } else {
            Err(format!("no track {index}"))
        }
    }

    /// The track whose automation lanes are meant: `master`, or a track's index.
    fn lane_track(&mut self, args: &[String], i: usize) -> Result<&mut crate::model::Track, String> {
        if args.get(i).map(String::as_str) == Some("master") {
            return Ok(&mut self.project.master);
        }
        let t = self.track_index(args, i)?;
        Ok(&mut self.project.tracks[t])
    }

    /// A MIDI clip's notes, takes, slices and layers.
    pub(super) fn midi_mut(&mut self, clip: Uid) -> Result<&mut crate::model::MidiData, String> {
        match self.project.clip_mut(clip).map(|c| &mut c.content) {
            Some(crate::model::ClipContent::Midi(m)) => Ok(m),
            Some(_) => Err("not a MIDI clip".into()),
            None => Err(format!("no clip {}", clip.0)),
        }
    }

    /// An output of a device on track `t` from `args[i]` (the device) and `args[i + 1]` (from 1).
    fn branch(&self, t: usize, args: &[String], i: usize) -> Result<crate::model::Branch, String> {
        let (at, source) = self.device(args, i)?;
        if at != t {
            return Err("a parallel chain is on the same track as the device whose output it takes".into());
        }
        let count = source.outputs().len();
        if count == 0 {
            return Err(format!("{} has one output", source.name));
        }
        let output: usize = arg(args, i + 1, "output")?;
        if !(1..=count).contains(&output) {
            return Err(format!("outputs count from 1 to {count}"));
        }
        Ok(crate::model::Branch { source: source.id, output: output - 1 })
    }

    fn device(&self, args: &[String], i: usize) -> Result<(usize, &Device), String> {
        let id = Uid(arg(args, i, "device id")?);
        self.project
            .tracks
            .iter()
            .enumerate()
            .find_map(|(t, track)| track.devices.iter().find(|d| d.id == id).map(|d| (t, d)))
            .ok_or_else(|| format!("no device {}", id.0))
    }

    /// What sound is taken from, said from `args[i]` on: by its key, or the names leading to it.
    fn source(&self, args: &[String], i: usize) -> Result<crate::model::AudioSource, String> {
        let steps: Vec<&str> = args.iter().skip(i).map(String::as_str).collect();
        self.project.find_source(&steps)
    }

    /// `none` or `from` a source, said from `args[i]` on.
    fn source_or_none(&self, args: &[String], i: usize) -> Result<Option<crate::model::AudioSource>, String> {
        match args.get(i).map(String::as_str) {
            Some("none") => Ok(None),
            Some("from") => self.source(args, i + 1).map(Some),
            _ => Err("expected none or from <source>".into()),
        }
    }

    fn source_text(&self, source: crate::model::AudioSource) -> String {
        source_text(source, &self.project.source_names(source))
    }

    /// Gives a Sampler what `sampler` plays, as a step called `label`.
    fn set_sampler(&mut self, id: Uid, sampler: crate::model::sampler::Sampler, label: &str) -> Result<(), String> {
        let device = self.project.tracks.iter_mut().flat_map(|t| &mut t.devices).find(|d| d.id == id).ok_or("no such device")?;
        device.sampler = Some(sampler);
        self.session.action_label = Some(label.into());
        Ok(())
    }

    /// The return at the index `args[i]` says.
    fn returned(&self, args: &[String], i: usize) -> Result<Uid, String> {
        let track = &self.project.tracks[self.track_index(args, i)?];
        if track.is_return { Ok(track.id) } else { Err(format!("\"{}\" is no return", track.name)) }
    }

    /// A parameter named from `args[i]` on: volume, pan, send and a return, or a device and a
    /// parameter index. Says how many arguments it took.
    fn target(&self, args: &[String], i: usize) -> Result<(crate::model::ParamTarget, usize), String> {
        Ok(match args.get(i).map(String::as_str) {
            Some("volume") => (crate::model::ParamTarget::Volume, 1),
            Some("pan") => (crate::model::ParamTarget::Pan, 1),
            Some("send") => (crate::model::ParamTarget::Send(self.returned(args, i + 1)?), 2),
            _ => {
                let (_, d) = self.device(args, i)?;
                let param: usize = arg(args, i + 1, "param index")?;
                if param >= d.params.len() {
                    return Err(format!("no param {param}"));
                }
                (crate::model::ParamTarget::Device { device: d.id, param }, 2)
            }
        })
    }

    /// Has an oscillator of the Polysynth `id` on track `t` play a wavetable.
    pub(super) fn set_table(&mut self, t: usize, id: Uid, osc: usize, table: &str) -> Result<(), String> {
        use crate::model::poly;
        if osc >= poly::OSC_COUNT {
            return Err("oscillator is 0, 1 or 2".into());
        }
        let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("no such device")?;
        let index = poly::TABLES.iter().position(|n| n.eq_ignore_ascii_case(table)).ok_or_else(|| format!("expected one of {}", poly::TABLES.join(", ")))?;
        for (param, v) in [(poly::MODE, 1.0), (poly::TABLE, index as f32)] {
            let p = &mut device.params[poly::osc(osc, param)];
            p.value = p.normalize(v);
        }
        self.session.action_label = Some("Wavetable".into());
        Ok(())
    }

    /// Has an oscillator of the Polysynth `id` on track `t` play a file.
    pub(super) fn load_oscillator(&mut self, t: usize, id: Uid, osc: usize, path: PathBuf) -> Result<(), String> {
        if osc >= crate::model::poly::OSC_COUNT {
            return Err("oscillator is 0, 1 or 2".into());
        }
        let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("no such device")?;
        device.load_oscillator_sample(osc, path);
        Ok(())
    }

    /// Gives the Kick Synth `id` on track `t` a file as its click.
    pub(super) fn load_click(&mut self, t: usize, id: Uid, path: PathBuf) -> Result<(), String> {
        if !path.is_file() {
            return Err(format!("no file {}", path.display()));
        }
        crate::ui::kick_editor::load_click(&mut self.project.tracks[t], id, path);
        self.session.action_label = Some("Load Click Sample".into());
        Ok(())
    }

    /// Whether a device of `kind` goes in the chain of the track at `t`, or why not.
    fn takes(&self, t: usize, kind: crate::model::DeviceKind) -> Result<(), String> {
        if self.project.tracks[t].chain_kind(None).takes(kind) { Ok(()) } else { Err("a return takes audio effects only".into()) }
    }

    fn state(&mut self) -> String {
        let mut out = String::new();
        let t = &self.session.transport;
        let (a, b) = self.project.loop_range;
        let _ = writeln!(
            out,
            "transport playing={} recording={} counting={} playhead={:.3} cue={} tempo={} loop={} {}..{} meter={}",
            t.playing,
            t.recording,
            t.counting,
            t.playhead,
            t.cue.map_or("-".to_string(), |c| format!("{c:.3}")),
            self.project.tempo,
            if t.looping { "on" } else { "off" },
            a,
            b,
            describe_meter(&self.project.meter_at(t.playhead))
        );
        let _ = writeln!(
            out,
            "view {} tabs {} editor-clip={} track={} midi-device={} file={}",
            self.session.layouts.current().name,
            self.session.tabbed_panels.iter().filter_map(|t| self.session.open_tab(t).map(|v| format!("{}={}", t.name, v.key()))).collect::<Vec<_>>().join(","),
            self.session.selection.editor_clip.map_or("-".into(), |c| c.0.to_string()),
            self.session
                .selection
                .track
                .and_then(|id| self.project.track(id))
                .map_or("-".into(), |t| t.name.clone()),
            self.session.midi_device.map_or("-".into(), |d| d.0.to_string()),
            self.path.as_ref().map_or("-".into(), |p| p.display().to_string())
        );
        match &self.audio.status {
            Some(s) => {
                let _ = writeln!(
                    out,
                    "audio {} {}Hz load={:.0}% xruns={}",
                    s.host,
                    s.sample_rate,
                    self.audio.load() * 100.0,
                    self.audio.xruns()
                );
            }
            None => {
                let _ = writeln!(out, "audio stopped {}", self.audio.error.clone().unwrap_or_default());
            }
        }
        for (i, track) in self.project.tracks.iter().enumerate() {
            let level = self.session.meters.get(&track.id).map_or(0.0, |m| m[0].max(m[1]));
            let _ = writeln!(
                out,
                "track {i} id={} \"{}\" mute={} solo={} clips={} level={:.3}{}{}{}{}{}{}",
                track.id.0,
                track.name,
                track.mute,
                track.solo,
                track.clips.len(),
                level,
                if track.invert { " inverted" } else { "" },
                if track.is_return { " return" } else if track.group { if track.collapsed { " group collapsed" } else { " group" } } else { "" },
                sends(track, &self.project),
                track.parent.map_or(String::new(), |p| format!(" parent={}", p.0)),
                if track.own_process { " own-process" } else { "" },
                match self.video.ofx.lead(track.id) {
                    0.0 => String::new(),
                    lead => format!(" ofx-lead={:.0}ms", lead * 1000.0),
                }
            );
            for d in &track.devices {
                let kind = d.plugin.as_ref().map_or("builtin", |p| p.format.key());
                let editor = if self.audio.plugins.editor_open(d.id) { " editor=open" } else { "" };
                let error = self
                    .audio
                    .plugins
                    .errors
                    .get(&d.id)
                    .map_or(String::new(), |e| format!(" error=\"{e}\""));
                let _ = writeln!(
                    out,
                    "  device id={} \"{}\" {} {} params={}{}{}{}{}{}{}{}",
                    d.id.0,
                    d.name,
                    d.kind.key(),
                    kind,
                    d.params.len(),
                    match (d.enabled, d.stands_in_for) {
                        (false, _) => " disabled".to_string(),
                        (true, Some(original)) => format!(" standing-in-for={}{}", original.0, if d.on() { "" } else { " (not needed here)" }),
                        (true, None) => String::new(),
                    },
                    d.branch.map_or(String::new(), |b| format!(" output={}:{}", b.source.0, b.output + 1)),
                    editor,
                    error,
                    match self.audio.plugins.latency(d.id) {
                        0 => String::new(),
                        n => format!(" latency={n}"),
                    },
                    match self.audio.plugins.process(d.id) {
                        crate::plugin::Process::Shared => "",
                        crate::plugin::Process::Own(_) => " process=own",
                        crate::plugin::Process::Track(_) => " process=track",
                    },
                    if self.session.selection.devices.contains(&d.id) { " selected" } else { "" }
                );
            }
        }
        let master = self.session.meters.get(&self.project.master.id).map_or(0.0, |m| m[0].max(m[1]));
        let _ = writeln!(out, "master level={master:.3}");
        let _ = write!(
            out,
            "plugins {}{}",
            self.session.plugin_list.len(),
            if self.session.scanning_plugins { " scanning" } else { "" }
        );
        out
    }

    pub(super) fn handle_command(&mut self, ctx: &egui::Context, line: &str) -> Reply {
        let args = split(line);
        let Some(command) = args.first().map(String::as_str) else {
            return err("empty command");
        };
        crate::report::command(line, &args);
        match self.run(ctx, command, &args) {
            Ok(reply) => reply,
            Err(e) => err(e),
        }
    }

    pub(super) fn run(&mut self, ctx: &egui::Context, command: &str, args: &[String]) -> Result<Reply, String> {
        let transport = &mut self.session.transport;
        Ok(match command {
            "ping" => ok("pong"),
            "help" => ok(HELP),
            "report" => {
                self.report_with(ctx, args[1..].join(" "));
                ok("")
            }
            "state" => ok(self.state()),
            "play" => {
                if !transport.playing {
                    transport.play();
                }
                ok("")
            }
            "pause" => {
                if transport.playing {
                    transport.pause();
                }
                ok("")
            }
            "stop" => {
                transport.stop();
                ok("")
            }
            "record" => {
                let want = match args.get(1).map(String::as_str) {
                    Some("on") => true,
                    Some("off") => false,
                    _ => !transport.recording,
                };
                if want != transport.recording {
                    transport.toggle_record();
                }
                ok("")
            }
            "midi-inputs" => {
                let mut out = String::new();
                for p in &self.midi.ports {
                    let _ = writeln!(out, "{} enabled={} connected={}", p.name, p.enabled, p.connected);
                }
                if let Some(e) = &self.midi.error {
                    let _ = writeln!(out, "error {e}");
                }
                let _ = write!(out, "activity={} target={}", self.midi.activity(), self.session.selection.track.map_or("-".into(), |t| t.0.to_string()));
                ok(out)
            }
            "midi-input" => {
                let name = args.get(1).ok_or("missing port name")?;
                let port = self.midi.ports.iter().find(|p| p.name.contains(name.as_str())).map(|p| p.name.clone()).ok_or("no such port")?;
                self.midi.set_enabled(&port, args.get(2).map(String::as_str) != Some("off"));
                ok(port)
            }
            "mpe" => {
                match args.get(1).map(String::as_str) {
                    Some("on") => self.midi.set_mpe(true),
                    Some("off") => self.midi.set_mpe(false),
                    None => {}
                    _ => return Err("expected on|off".into()),
                }
                ok(if self.midi.mpe() { "on" } else { "off" })
            }
            "midi-send" => {
                use crate::audio::LiveEvent;
                let event = match args.get(1).map(String::as_str) {
                    Some("on") => LiveEvent::Note { channel: 0, pitch: arg(args, 2, "pitch")?, velocity: arg::<f32>(args, 3, "velocity").unwrap_or(100.0) / 127.0 },
                    Some("off") => LiveEvent::Note { channel: 0, pitch: arg(args, 2, "pitch")?, velocity: 0.0 },
                    Some("cc") => LiveEvent::Control { channel: 0, controller: arg(args, 2, "controller")?, value: arg(args, 3, "value")? },
                    Some("bend") => LiveEvent::Bend { channel: 0, value: arg(args, 2, "value")? },
                    Some("raw") => {
                        let bytes: Vec<u8> = args[2..].iter().map(|b| u8::from_str_radix(b.trim_start_matches("0x"), 16)).collect::<Result<_, _>>().map_err(|_| "expected hex bytes")?;
                        LiveEvent::parse(&bytes).ok_or("unsupported message")?
                    }
                    _ => return Err("expected on|off|cc|bend|raw".into()),
                };
                if !self.midi.send(event) {
                    return Err("audio engine not running".into());
                }
                ok("")
            }
            "clip-loop" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let clip = self.project.clip_mut(id).ok_or("no such clip")?;
                clip.loop_region = match args.get(2).map(String::as_str) {
                    Some("off") => None,
                    Some(_) => {
                        let (a, b): (f64, f64) = (arg(args, 2, "start")?, arg(args, 3, "end")?);
                        if b <= a {
                            return Err("loop end must be after start".into());
                        }
                        Some((a, b))
                    }
                    None => return Ok(ok(clip.loop_region.map_or("off".into(), |(a, b)| format!("{a} {b}")))),
                };
                self.session.action_label = Some("Clip Loop".into());
                ok("")
            }
            "takes" => {
                let id = Uid(arg(args, 1, "clip id")?);
                match self.project.clip(id).map(|c| &c.content) {
                    Some(crate::model::ClipContent::Midi(m)) => {
                        let mut out = format!("notes={} takes={}\n", m.notes.len(), m.takes.len());
                        for t in &m.takes {
                            let pitches: Vec<String> = t.notes.iter().map(|n| format!("{}@{:.3}+{:.3}", n.pitch, n.start, n.length)).collect();
                            let _ = writeln!(out, "take {} {}", t.id, pitches.join(" "));
                        }
                        for c in &m.comp {
                            let _ = writeln!(out, "comp {:.3}..{:.3} take {}", c.start, c.end, c.take);
                        }
                        let pitches: Vec<String> = m.notes.iter().map(|n| format!("{}@{:.3}+{:.3}", n.pitch, n.start, n.length)).collect();
                        let _ = write!(out, "active {}", pitches.join(" "));
                        ok(out)
                    }
                    Some(crate::model::ClipContent::Audio(m)) => {
                        let file = |p: Option<&std::path::Path>| p.map_or("-".into(), |p| p.display().to_string());
                        let mut out = format!("file={} takes={}\n", file(m.path.as_deref()), m.takes.len());
                        for t in &m.takes {
                            let _ = writeln!(out, "take {} shift={:.4} file={}", t.id, t.shift, file(t.path.as_deref()));
                        }
                        for c in &m.comp {
                            let _ = writeln!(out, "comp {:.3}..{:.3} take {}", c.start, c.end, c.take);
                        }
                        ok(out.trim_end().to_string())
                    }
                    _ => return Err("not a MIDI or audio clip".into()),
                }
            }
            "comp" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let take: u32 = arg(args, 2, "take id")?;
                let (start, end): (f64, f64) = (arg(args, 3, "start")?, arg(args, 4, "end")?);
                match self.project.clip_mut(id).map(|c| &mut c.content) {
                    Some(crate::model::ClipContent::Midi(m)) => {
                        if take != 0 && !m.takes.iter().any(|t| t.id == take) {
                            return Err("no such take (0 is the drawn notes)".into());
                        }
                        m.comp_range(take, start, end);
                    }
                    Some(crate::model::ClipContent::Audio(m)) => {
                        if take != 0 && !m.takes.iter().any(|t| t.id == take) {
                            return Err("no such take (0 is the clip's own file)".into());
                        }
                        m.comp_range(take, start, end);
                    }
                    _ => return Err("not a MIDI or audio clip".into()),
                }
                self.session.action_label = Some("Comp Takes".into());
                ok("")
            }
            "seek" => {
                transport.seek(arg(args, 1, "beat")?);
                ok("")
            }
            "loop" => {
                transport.looping = args.get(1).map(String::as_str) == Some("on");
                if let (Ok(start), Ok(end)) = (arg::<f64>(args, 2, "start"), arg::<f64>(args, 3, "end"))
                    && end > start
                {
                    self.project.loop_range = (start.max(0.0), end);
                }
                ok("")
            }
            "scale" | "swing" | "time-signature" => {
                let at = self.session.transport.playhead;
                let mut meter = self.project.meter_at(at);
                set_meter(&mut meter, &args[0], &args[1..])?;
                self.project.set_meter_at(at, meter);
                ok("")
            }
            "sections" => ok(self.project.meters().iter().map(describe_meter).collect::<Vec<_>>().join("\n")),
            "section-add" => match self.project.add_section(arg(args, 1, "beat")?) {
                Some(start) => {
                    self.session.action_label = Some("Add Section".into());
                    ok(start.to_string())
                }
                None => return Err("a section already starts there".into()),
            },
            "section-remove" => {
                let start: f64 = arg(args, 1, "start")?;
                if !self.project.sections.iter().any(|s| s.start == start) {
                    return Err("no section starts there".into());
                }
                self.project.remove_section(start);
                self.session.action_label = Some("Remove Section".into());
                ok("")
            }
            "section-move" => {
                let from: f64 = arg(args, 1, "from")?;
                let moved = self.project.move_section(from, arg(args, 2, "to")?);
                if moved == from {
                    return Err("cannot move there".into());
                }
                self.session.action_label = Some("Move Section".into());
                ok("")
            }
            "section-set" => {
                let at: f64 = arg(args, 1, "beat")?;
                let mut meter = self.project.meter_at(at);
                let key = args.get(2).ok_or("expected scale|swing|time-signature")?;
                set_meter(&mut meter, key, &args[3..])?;
                self.project.set_meter_at(at, meter);
                self.session.action_label = Some("Edit Section".into());
                ok("")
            }
            "tempo" => {
                self.project.tempo = arg::<f64>(args, 1, "bpm")?.clamp(20.0, 400.0);
                ok("")
            }
            "view" => {
                let name = args.get(1).ok_or("expected a layout name or index")?;
                self.session.layouts.current = self.session.layouts.find(name).ok_or_else(|| format!("no layout {name}"))?;
                ok(self.session.layouts.current().name.clone())
            }
            "layout" => {
                use crate::ui::layout::{Dock, Panel, Request};
                let layouts = &mut self.session.layouts;
                match args.get(1).map(String::as_str) {
                    None => {
                        let mut out = String::new();
                        for (i, l) in layouts.list.iter().enumerate() {
                            let _ = writeln!(out, "{}{i} {}", if i == layouts.current { ">" } else { " " }, l.describe());
                        }
                        return Ok(ok(out.trim_end().to_string()));
                    }
                    Some("add") => {
                        layouts.duplicate(args.get(2).cloned());
                    }
                    Some("remove") => {
                        let i = layouts.find(args.get(2).ok_or("missing layout")?).ok_or("no such layout")?;
                        if !layouts.remove(i) {
                            return Err("the last layout stays".into());
                        }
                    }
                    Some("rename") => {
                        let name = args.get(2).ok_or("missing name")?.clone();
                        layouts.current_mut().name = name;
                    }
                    Some("place") => {
                        let panel = Panel::find(args.get(2).ok_or("missing panel")?, &self.session.tabbed_panels).ok_or("expected a view (arranger|mixer|inspector|editor|devices|automation|paint|scope|meters|preview|browser|history|bank|launcher) or a tabbed panel's name")?;
                        let request = match args.get(3).map(String::as_str) {
                            Some("off") => Request::Hide(panel),
                            Some(d) => Request::Place(panel, Dock::from_key(d).ok_or("expected left|right|top|bottom|center|window|off")?),
                            None => return Err("missing place".into()),
                        };
                        let at = eframe::egui::pos2(arg(args, 4, "x").unwrap_or(160.0), arg(args, 5, "y").unwrap_or(140.0));
                        crate::ui::transport::apply_layout_request(&mut self.session, request, at);
                    }
                    Some("size") => {
                        let px: f32 = arg(args, 3, "size")?;
                        let layout = layouts.current_mut();
                        match args.get(2).and_then(|d| Dock::from_key(d)) {
                            Some(Dock::Left) => layout.left_width = px,
                            Some(Dock::Right) => layout.right_width = px,
                            Some(dock) if Dock::ACROSS.contains(&dock) => *layout.height_mut(dock) = px,
                            _ => return Err("expected left|right|top|bottom".into()),
                        }
                        layouts.generation += 1;
                    }
                    Some("share") => {
                        let panel = Panel::find(args.get(2).ok_or("missing panel")?, &self.session.tabbed_panels).ok_or("unknown panel")?;
                        let share: f32 = arg(args, 3, "share")?;
                        let layout = layouts.current_mut();
                        for slot in layout.slots_mut().filter(|s| s.panel == panel) {
                            slot.share = share.max(0.05);
                        }
                    }
                    _ => return Err("expected add|remove|rename|place|size|share".into()),
                }
                ok(self.session.layouts.current().describe())
            }
            "tab" => {
                let key = args.get(1).map(String::as_str).unwrap_or("");
                let view = crate::ui::layout::View::from_key(if key == "clip" { "editor" } else { key }).ok_or("expected a view: editor|devices|automation|history|…")?;
                self.session.show_view(view);
                ok("")
            }
            "tabbed-panel" => {
                use crate::ui::layout::{TabbedPanel, View};
                let views = |from: usize| -> Result<Vec<View>, String> { args[from.min(args.len())..].iter().map(|k| View::from_key(k).ok_or_else(|| format!("no view {k}"))).collect() };
                let list = &mut self.session.tabbed_panels;
                let index = |list: &[TabbedPanel], name: &str| list.iter().position(|t| t.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("no tabbed panel {name}"));
                match args.get(1).map(String::as_str) {
                    None | Some("list") => {
                        let lines: Vec<String> = list.iter().map(|t| format!("{}: {}", t.name, t.tabs.iter().map(|v| v.key()).collect::<Vec<_>>().join(" "))).collect();
                        return Ok(ok(lines.join("\n")));
                    }
                    Some("add") => {
                        let name = TabbedPanel::free_name(list, args.get(2).ok_or("missing name")?, None);
                        list.push(TabbedPanel { name: name.clone(), tabs: views(3)? });
                        TabbedPanel::save(list);
                        return Ok(ok(name));
                    }
                    Some("tabs") => {
                        let i = index(list, args.get(2).ok_or("missing name")?)?;
                        list[i].tabs = views(3)?;
                        TabbedPanel::save(list);
                    }
                    Some("rename") => {
                        let i = index(list, args.get(2).ok_or("missing name")?)?;
                        let name = crate::ui::layout::rename_tabbed(&mut self.session, i, args.get(3).ok_or("missing new name")?);
                        return Ok(ok(name));
                    }
                    Some("remove") => {
                        let i = index(list, args.get(2).ok_or("missing name")?)?;
                        crate::ui::layout::remove_tabbed(&mut self.session, i);
                    }
                    _ => return Err("expected list|add|tabs|rename|remove".into()),
                }
                ok("")
            }
            "render" => {
                let path = PathBuf::from(args.get(1).ok_or("expected an output path")?);
                if args.iter().any(|a| a == "loop") {
                    self.project.settings.render_loop = true;
                } else if args.iter().any(|a| a == "song") {
                    self.project.settings.render_loop = false;
                }
                let target = self.begin_render(path)?;
                ok(target.display().to_string())
            }
            "render-status" => match (&self.render, &self.session.render_status) {
                (Some(job), Some((p, stage))) => ok(format!("rendering {} {:.0}% {stage}", job.path.display(), p * 100.0)),
                (None, Some((_, stage))) => ok(format!("preparing {stage}")),
                _ => ok(format!("idle {}", self.session.status.as_ref().map_or("", |s| s.0.as_str()))),
            },
            "render-cancel" => {
                self.session.render_cancel = true;
                ok("")
            }
            "automation" => {
                let track = self.lane_track(args, 1)?;
                let mut out = String::new();
                for (i, lane) in track.automation.iter().enumerate() {
                    let _ = writeln!(out, "lane {i} {}", track.param_label(lane.target));
                    for (j, p) in lane.points.iter().enumerate() {
                        let _ = writeln!(out, "{}", point_line(j, p));
                    }
                }
                ok(out.trim_end().to_string())
            }
            "theme" => match args.get(1) {
                Some(_) => {
                    crate::ui::theme::switch(ctx, &args[1..].join(" "))?;
                    ok(crate::ui::theme::name())
                }
                None => {
                    let current = crate::ui::theme::name();
                    let list: Vec<String> = crate::ui::theme::themes()
                        .into_iter()
                        .map(|(name, t)| format!("{}{name}{}", if name == current { "*" } else { " " }, t.err().map_or(String::new(), |e| format!(" (error: {e})"))))
                        .collect();
                    ok(list.join("\n"))
                }
            },
            "waveform-colors" => {
                let key = args.get(1).map(String::as_str).unwrap_or("");
                let colors = crate::ui::theme::WaveColors::ALL.into_iter().find(|w| w.key() == key).ok_or("expected track|spectrum|loudness")?;
                crate::ui::theme::set_wave_colors(colors);
                ok("")
            }
            "duplicate-track" => {
                let mut ids = Vec::new();
                for i in 1..args.len().max(2) {
                    ids.push(self.project.tracks[self.track_index(args, i)?].id);
                }
                let made = self.duplicate_tracks(&ids);
                ok(made.iter().filter_map(|id| self.project.track_index(*id)).map(|i| i.to_string()).collect::<Vec<_>>().join(" "))
            }
            "show-automation" => {
                self.session.show_automation = args.get(1).map(String::as_str) != Some("off");
                ok("")
            }
            "expand-automation" => {
                let open = match args.get(1).map(String::as_str) {
                    Some("on") => Some(true),
                    Some("off") => Some(false),
                    None => None,
                    Some(_) => return Err("expected on|off".into()),
                };
                let open = crate::ops::expand_automation(&mut self.project, &mut self.session.show_automation, open).ok_or("no track has automation lanes")?;
                self.session.action_label = Some(if open { "Expand All Automation" } else { "Collapse All Automation" }.into());
                ok(if open { "on" } else { "off" })
            }
            "automation-lane" => {
                let (target, _) = self.target(args, 2)?;
                let track = self.lane_track(args, 1)?;
                if !track.automatable(target) {
                    return Err(fixed(target));
                }
                let lane = track.ensure_lane(target);
                track.automation_open = true;
                ok(lane.to_string())
            }
            "automation-point" => {
                let l: usize = arg(args, 2, "lane")?;
                let lane = self.lane_track(args, 1)?.automation.get_mut(l).ok_or_else(|| format!("no lane {l}"))?;
                match args.get(3).map(String::as_str) {
                    Some("add") => {
                        let point = crate::model::AutomationPoint::new(arg::<f64>(args, 4, "beat")?.max(0.0), arg::<f32>(args, 5, "value")?.clamp(0.0, 1.0));
                        ok(lane.insert(point).to_string())
                    }
                    Some("remove") => {
                        let i: usize = arg(args, 4, "index")?;
                        if i >= lane.points.len() {
                            return Err(format!("no point {i}"));
                        }
                        lane.points.remove(i);
                        ok("")
                    }
                    Some("set") => {
                        let i: usize = arg(args, 4, "index")?;
                        let mut point = *lane.points.get(i).ok_or_else(|| format!("no point {i}"))?;
                        edit_point(&mut point, &args[5..])?;
                        lane.points[i] = point;
                        lane.sort();
                        ok("")
                    }
                    _ => return Err("expected add|set|remove".into()),
                }
            }
            "group" => {
                let mut ids = Vec::new();
                for i in 1..args.len() {
                    ids.push(self.project.tracks[self.track_index(args, i)?].id);
                }
                let id = self.project.group_tracks(&ids).ok_or("nothing to group")?;
                self.session.action_label = Some("Group Tracks".into());
                ok(id.0.to_string())
            }
            "ungroup" => {
                let id = self.project.tracks[self.track_index(args, 1)?].id;
                self.project.ungroup(id);
                self.session.action_label = Some("Ungroup".into());
                ok("")
            }
            "move-to-group" => {
                let id = self.project.tracks[self.track_index(args, 1)?].id;
                let group = match args.get(2).map(String::as_str) {
                    Some("none") | None => None,
                    Some(_) => Some(self.project.tracks[self.track_index(args, 2)?].id),
                };
                if !self.project.move_into(id, group) {
                    return Err("cannot move there".into());
                }
                ok("")
            }
            "collapse" => {
                let index = self.track_index(args, 1)?;
                let on = args.get(2).map(String::as_str) != Some("off");
                self.project.tracks[index].collapsed = on;
                ok("")
            }
            "select" => {
                let t = self.track_index(args, 1)?;
                self.session.selection.track = Some(self.project.tracks[t].id);
                ok("")
            }
            "clips" => {
                let mut out = String::new();
                for (t, track) in self.project.tracks.iter().enumerate() {
                    for c in &track.clips {
                        let slices: Vec<String> = c.content.slices().iter().map(|s| format!("{}+{}{}", s.start, s.length, if s.reversed { "r" } else { "" })).collect();
                        let slices = if slices.is_empty() { String::new() } else { format!(" slices={}", slices.join(",")) };
                        let media = match &c.content {
                            crate::model::ClipContent::Midi(m) => format!("notes={}{slices}", m.notes.len()),
                            crate::model::ClipContent::Audio(m) | crate::model::ClipContent::Video(m) => format!(
                                "media={}{slices}{}",
                                m.path.as_ref().map_or("-".into(), |p| p.display().to_string()),
                                if c.fade_in > 0.0 || c.fade_out > 0.0 { format!(" fades={}/{}", c.fade_in, c.fade_out) } else { String::new() }
                            ),
                            crate::model::ClipContent::Animation(d) => format!("frames={}{slices}", d.frames.len()),
                        };
                        let _ = writeln!(
                            out,
                            "{} track={t} {} \"{}\" start={} length={} offset={}{}{} {media}",
                            c.id.0,
                            c.kind().label(),
                            c.name,
                            c.start,
                            c.length,
                            c.offset,
                            c.loop_region.map_or(String::new(), |(a, b)| format!(" loop={a}..{b}")),
                            c.link.map_or(String::new(), |l| format!(" link={}", l.0))
                        );
                    }
                }
                ok(out.trim_end().to_string())
            }
            "played" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let clip = self.project.clip(id).ok_or_else(|| format!("no clip {}", id.0))?;
                if clip.kind() != crate::model::ClipKind::Midi {
                    return Err("not a MIDI clip".into());
                }
                let lines: Vec<String> = clip.laid_notes(&|_| true).iter().map(|n| format!("pitch={} start={} length={} velocity={:.2}", n.pitch, n.start, n.length, n.velocity)).collect();
                ok(lines.join("\n"))
            }
            "notes" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let clip = self.project.clip(id).ok_or_else(|| format!("no clip {}", id.0))?;
                let crate::model::ClipContent::Midi(m) = &clip.content else { return Err("not a MIDI clip".into()) };
                let mut out = String::new();
                for n in &m.notes {
                    let sel = if self.session.selection.notes.contains(&n.id) { "*" } else { " " };
                    let _ = write!(out, "{sel}{} pitch={} start={} length={} velocity={:.2}", n.id, n.pitch, n.start, n.length, n.velocity);
                    if n.pan != 0.0 {
                        let _ = write!(out, " pan={:.2}", n.pan);
                    }
                    for kind in crate::model::ExpressionKind::ALL.into_iter().filter(|k| !n.curve(*k).is_empty()) {
                        let _ = write!(out, " {}={}", kind.key(), crate::model::curve_text(n.curve(kind), kind).replace(' ', ","));
                    }
                    out.push('\n');
                }
                ok(out.trim_end().to_string())
            }
            "note-slide" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let note: u32 = arg(args, 2, "note id")?;
                let clip = self.project.clip_mut(id).ok_or_else(|| format!("no clip {}", id.0))?;
                let crate::model::ClipContent::Midi(m) = &mut clip.content else { return Err("not a MIDI clip".into()) };
                let n = m.notes.iter_mut().find(|n| n.id == note).ok_or("no such note")?;
                match args.get(3).map(String::as_str) {
                    Some("off") => n.slide.clear(),
                    Some(text) if text.contains(':') => n.slide = crate::model::parse_curve(&args[3..].join(" "), crate::model::ExpressionKind::Pitch).ok_or("expected fraction:semitones pairs")?,
                    Some(_) => n.set_slide(arg(args, 3, "knee 0..1")?, arg(args, 4, "semitones")?),
                    None => return Err("expected off | <knee> <semitones> | <fraction:semitones>...".into()),
                }
                self.session.action_label = Some("Slide Note".into());
                ok(crate::model::curve_text(&n.slide, crate::model::ExpressionKind::Pitch))
            }
            "note-cut" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let note: u32 = arg(args, 2, "note id")?;
                let beat: f64 = arg(args, 3, "beat of the content")?;
                let m = self.midi_mut(id)?;
                let index = m.notes.iter().position(|n| n.id == note).ok_or("no such note")?;
                let made = crate::model::cut_note(&mut m.notes, index, beat).ok_or("the beat isn't inside the note")?;
                self.session.action_label = Some("Cut Note".into());
                ok(made.to_string())
            }
            "note-expression" => {
                use crate::model::ExpressionKind;
                let id = Uid(arg(args, 1, "clip id")?);
                let note: u32 = arg(args, 2, "note id")?;
                let kind = args.get(3).and_then(|k| ExpressionKind::from_key(k)).ok_or("expected pitch|pressure|timbre")?;
                let clip = self.project.clip_mut(id).ok_or_else(|| format!("no clip {}", id.0))?;
                let crate::model::ClipContent::Midi(m) = &mut clip.content else { return Err("not a MIDI clip".into()) };
                let n = m.notes.iter_mut().find(|n| n.id == note).ok_or("no such note")?;
                match args.get(4).map(String::as_str) {
                    Some("off") => n.curve_mut(kind).clear(),
                    Some(_) => *n.curve_mut(kind) = crate::model::parse_curve(&args[4..].join(" "), kind).ok_or("expected fraction:value[:shape] pairs")?,
                    None => return Err("expected off | <fraction:value[:shape]>...".into()),
                }
                self.session.action_label = Some(format!("Edit {}", kind.label()));
                ok(crate::model::curve_text(n.curve(kind), kind))
            }
            "note-lane" => {
                use crate::session::NoteLane;
                if let Some(key) = args.get(1) {
                    self.session.note_lane = NoteLane::from_key(key).ok_or("expected velocity|pan")?;
                }
                ok(self.session.note_lane.key())
            }
            "note-curve" => {
                if let Some(key) = args.get(1) {
                    self.session.expression = crate::model::ExpressionKind::from_key(key).ok_or("expected pitch|pressure|timbre")?;
                    self.session.show_expression = true;
                }
                ok(self.session.expression.key())
            }
            "fold" => {
                if let Some(state) = args.get(1) {
                    self.session.fold = state != "off";
                }
                ok(if self.session.fold { "on" } else { "off" })
            }
            "show-expression" => {
                self.session.show_expression = args.get(1).map(String::as_str) != Some("off");
                self.session.expression_edit &= self.session.show_expression;
                ok("")
            }
            "expression-edit" => {
                self.session.expression_edit = args.get(1).map(String::as_str) != Some("off");
                self.session.show_expression |= self.session.expression_edit;
                ok("")
            }
            "note-pan" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let note: u32 = arg(args, 2, "note id")?;
                let pan: f32 = arg(args, 3, "pan -1..1")?;
                let clip = self.project.clip_mut(id).ok_or_else(|| format!("no clip {}", id.0))?;
                let crate::model::ClipContent::Midi(m) = &mut clip.content else { return Err("not a MIDI clip".into()) };
                let n = m.notes.iter_mut().find(|n| n.id == note).ok_or("no such note")?;
                n.pan = pan.clamp(-1.0, 1.0);
                self.session.action_label = Some("Note Pan".into());
                ok("")
            }
            "show-layers" => {
                self.session.show_layers = args.get(1).map(String::as_str) != Some("off");
                ok("")
            }
            "note-layer" => {
                use crate::model::note_ops::{LayerKind, NoteLayer};
                let clip = Uid(arg(args, 1, "clip id")?);
                let index = |i: usize| -> Result<usize, String> { arg(args, i, "layer index") };
                let count = self.midi_mut(clip)?.layers.len();
                let check = |i: usize| if i < count { Ok(i) } else { Err(format!("no layer {i}")) };
                match args.get(2).map(String::as_str) {
                    None | Some("list") => {
                        let lines: Vec<String> = self
                            .midi_mut(clip)?
                            .layers
                            .iter()
                            .enumerate()
                            .map(|(i, l)| {
                                let s = &l.settings;
                                let settings = match l.kind {
                                    LayerKind::Quantize => format!("strength={} ends={} pattern={} accent={}", s.strength, s.ends, s.pattern.key(), s.accent),
                                    LayerKind::Arpeggiate => format!("direction={} octaves={} gate={}", s.direction.key(), s.octaves, s.gate),
                                    LayerKind::Legato => format!("gap={}", s.gap),
                                    LayerKind::Slide => format!("glide={}", s.glide),
                                    LayerKind::Strum => format!("spread={} direction={} ramp={}", s.spread, s.direction.key(), s.ramp),
                                    LayerKind::Humanize => format!("velocity={} pan={} pressure={} timbre={} seed={}", s.velocity, s.pan, s.pressure, s.timbre, s.seed),
                                };
                                format!("{i} {} {}..{} grid={} {} {settings}", l.kind.key(), l.start, l.end, l.grid, if l.enabled { "on" } else { "off" })
                            })
                            .collect();
                        return Ok(ok(lines.join("\n")));
                    }
                    Some("add") => {
                        let key = args.get(3).ok_or("missing kind")?;
                        let kind = LayerKind::from_key(key).ok_or("expected quantize|arpeggiate|legato|slide|strum|humanize")?;
                        let (start, end): (f64, f64) = (arg(args, 4, "start")?, arg(args, 5, "end")?);
                        if end <= start {
                            return Err("end must be after start".into());
                        }
                        let grid: f64 = args.get(6).and_then(|g| g.parse().ok()).unwrap_or(0.25);
                        let id = self.project.new_id();
                        self.midi_mut(clip)?.layers.push(NoteLayer::new(id, kind, start.max(0.0), end, grid));
                        self.session.action_label = Some(format!("{} Layer", kind.label()));
                    }
                    Some("move") => {
                        let i = check(index(3)?)?;
                        let (start, end): (f64, f64) = (arg(args, 4, "start")?, arg(args, 5, "end")?);
                        let l = &mut self.midi_mut(clip)?.layers[i];
                        (l.start, l.end) = (start.max(0.0), end.max(start + 1e-3));
                        self.session.action_label = Some("Move Layer".into());
                    }
                    Some("toggle") => {
                        let i = check(index(3)?)?;
                        let l = &mut self.midi_mut(clip)?.layers[i];
                        l.enabled = !l.enabled;
                        self.session.action_label = Some("Toggle Layer".into());
                    }
                    Some("apply") => {
                        let i = check(index(3)?)?;
                        let track = self.project.clip_track(clip).map(|t| t.id).ok_or("no such clip")?;
                        let origin = self.project.clip(clip).map_or(0.0, |c| c.start - c.offset);
                        let layer = self.midi_mut(clip)?.layers[i].clone();
                        let within = match (args.get(4), args.get(5)) {
                            (Some(_), Some(_)) => Some((arg(args, 4, "start")?, arg(args, 5, "end")?)),
                            _ => crate::ui::note_layers::apply_range(&self.session, track, origin, &layer),
                        };
                        let spares: Vec<Uid> = (0..=i).map(|_| self.project.new_id()).collect();
                        if !crate::model::note_ops::bake_layer(self.midi_mut(clip)?, i, within, &spares) {
                            return Err("the layer is outside that time range".into());
                        }
                        self.session.action_label = Some("Apply Layer".into());
                    }
                    Some("set") => {
                        use crate::model::note_ops::{Direction, Pattern};
                        let i = check(index(3)?)?;
                        let key = args.get(4).ok_or("missing setting")?.as_str();
                        let value = args.get(5).ok_or("missing value")?;
                        let number = || value.parse::<f64>().map_err(|_| format!("{value} is not a number"));
                        let l = &mut self.midi_mut(clip)?.layers[i];
                        match key {
                            "grid" => l.grid = number()?.max(1.0 / 64.0),
                            "strength" => l.settings.strength = number()?.clamp(0.0, 1.0),
                            "ends" => l.settings.ends = matches!(value.as_str(), "on" | "true" | "1"),
                            "pattern" => l.settings.pattern = Pattern::from_key(value).ok_or("expected grid|triplets|swing|shuffle|dotted|push")?,
                            "accent" => l.settings.accent = number()?.clamp(0.0, 1.0),
                            "ramp" => l.settings.ramp = number()?.clamp(-0.5, 0.5),
                            "direction" => l.settings.direction = Direction::from_key(value).ok_or("expected up|down|updown|random")?,
                            "octaves" => l.settings.octaves = number()?.clamp(1.0, 4.0) as u8,
                            "gate" => l.settings.gate = number()?.clamp(0.05, 1.0),
                            "gap" => l.settings.gap = number()?.clamp(-0.25, 0.25),
                            "glide" => l.settings.glide = number()?.clamp(0.05, 1.0),
                            "spread" => l.settings.spread = number()?.clamp(0.0, 0.25),
                            "velocity" => l.settings.velocity = number()?.clamp(0.0, 0.5),
                            "pan" => l.settings.pan = number()?.clamp(0.0, 0.5),
                            "pressure" => l.settings.pressure = number()?.clamp(0.0, 0.5),
                            "timbre" => l.settings.timbre = number()?.clamp(0.0, 0.5),
                            "seed" => l.settings.seed = number()?.max(0.0) as u32,
                            _ => return Err("expected grid|strength|ends|pattern|accent|direction|octaves|gate|gap|glide|spread|ramp|velocity|pan|pressure|timbre|seed".into()),
                        }
                        self.session.action_label = Some("Layer Settings".into());
                    }
                    Some("order") => {
                        let (from, to) = (check(index(3)?)?, check(index(4)?)?);
                        let layers = &mut self.midi_mut(clip)?.layers;
                        let layer = layers.remove(from);
                        layers.insert(to, layer);
                        self.session.action_label = Some("Reorder Layers".into());
                    }
                    Some("remove") => {
                        let i = check(index(3)?)?;
                        self.midi_mut(clip)?.layers.remove(i);
                        self.session.action_label = Some("Delete Layer".into());
                    }
                    Some(other) => return Err(format!("unknown note-layer action {other}")),
                }
                ok("")
            }
            "notes-edit" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let grid: f64 = args.get(3).and_then(|g| g.parse().ok()).unwrap_or(match self.session.snap() {
                    crate::session::Snap::Grid(g) => g,
                    crate::session::Snap::Off => 0.25,
                });
                let selected = self.session.selection.notes.clone();
                let clip = self.project.clip_mut(id).ok_or_else(|| format!("no clip {}", id.0))?;
                let crate::model::ClipContent::Midi(m) = &mut clip.content else { return Err("not a MIDI clip".into()) };
                let (picked, label) = match args.get(2).map(String::as_str) {
                    Some("quantize") => (crate::model::note_ops::quantize(&mut m.notes, &selected, grid), "Quantize Notes"),
                    Some("arpeggiate") => (crate::model::note_ops::arpeggiate(&mut m.notes, &selected, grid), "Arpeggiate"),
                    Some("legato") => (crate::model::note_ops::legato(&mut m.notes, &selected), "Legato"),
                    _ => return Err("expected quantize|arpeggiate|legato".into()),
                };
                if !selected.is_empty() {
                    self.session.selection.notes = picked;
                }
                self.session.action_label = Some(label.into());
                ok(m.notes.len().to_string())
            }
            "link-clips" | "unlink-clips" => {
                let ids: Vec<Uid> = args[1..].iter().map(|a| a.parse().map(Uid).map_err(|_| format!("invalid clip id {a}"))).collect::<Result<_, _>>()?;
                let n = if command == "link-clips" { self.project.link_clips(&ids) } else { self.project.unlink_clips(&ids) };
                if n > 0 {
                    self.session.action_label = Some(if command == "link-clips" { format!("Link {n} Clips") } else { "Unlink Clips".into() });
                }
                ok(n.to_string())
            }
            "link-identical" => {
                let t = self.track_index(args, 1)?;
                let ids: Vec<Uid> = self.project.tracks[t].clips.iter().map(|c| c.id).collect();
                let n = self.project.link_clips(&ids);
                if n > 0 {
                    self.session.action_label = Some(format!("Link {n} Clips"));
                }
                ok(n.to_string())
            }
            "select-clips" => {
                self.session.selection.clips.clear();
                for a in &args[1..] {
                    let id = Uid(a.parse().map_err(|_| format!("invalid clip id {a}"))?);
                    self.project.locate_clip(id).ok_or_else(|| format!("no clip {}", id.0))?;
                    self.session.selection.clips.insert(id);
                }
                ok("")
            }
            "synth-editor" => {
                let t = self.track_index(args, 1)?;
                let id = self.project.tracks[t].devices.iter().find(|d| crate::ui::synth_editor::has_editor(d)).map(|d| d.id).ok_or("no instrument with an editor on that track")?;
                if args.get(2).map(String::as_str) == Some("close") {
                    self.session.synth_editors.remove(&id);
                } else {
                    self.session.synth_editors.insert(id);
                }
                ok(id.0.to_string())
            }
            "synth-table" => {
                let t = self.track_index(args, 1)?;
                let osc: usize = arg(args, 2, "oscillator")?;
                let name = args.get(3).ok_or("missing table")?.clone();
                let id = self.project.tracks[t].devices.iter().find(|d| d.name == "Polysynth" && d.plugin.is_none()).map(|d| d.id).ok_or("no Polysynth on that track")?;
                self.set_table(t, id, osc, &name)?;
                ok("")
            }
            "kick-sample" => {
                let t = self.track_index(args, 1)?;
                let id = self.project.tracks[t].devices.iter().find(|d| d.name == "Kick Synth" && d.plugin.is_none()).map(|d| d.id).ok_or("no Kick Synth on that track")?;
                self.load_click(t, id, PathBuf::from(args[2..].join(" ")))?;
                ok("")
            }
            "synth-sample" => {
                let t = self.track_index(args, 1)?;
                let osc: usize = arg(args, 2, "oscillator")?;
                let path = PathBuf::from(args.get(3).ok_or("missing path")?);
                let id = self.project.tracks[t].devices.iter().find(|d| d.name == "Polysynth" && d.plugin.is_none()).map(|d| d.id).ok_or("no Polysynth on that track")?;
                self.load_oscillator(t, id, osc, path)?;
                ok("")
            }
            "fm-algorithm" | "fm-voice" => {
                let (t, d) = self.device(args, 1)?;
                if d.name != "FM Synth" || d.plugin.is_some() {
                    return Err(format!("device {} is no FM Synth", d.id.0));
                }
                let id = d.id;
                if command == "fm-algorithm" {
                    let Some(_) = args.get(2) else {
                        return Ok(ok(crate::model::fm::algorithm_of(&d.params).map_or("its own".into(), |i| (i + 1).to_string())));
                    };
                    let n: usize = arg(args, 2, "algorithm")?;
                    if !(1..=crate::model::fm::ALGORITHMS.len()).contains(&n) {
                        return Err("algorithm is 1 to 32".into());
                    }
                    crate::ui::fm_editor::load_algorithm(&mut self.project.tracks[t], id, n - 1, &mut self.session);
                    return Ok(ok(""));
                }
                let path = PathBuf::from(args.get(3..).filter(|a| !a.is_empty()).ok_or("missing path")?.join(" "));
                let voices = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display())).and_then(|bytes| crate::model::dx7::read(&bytes))?;
                if args[2] == "list" {
                    return Ok(ok(voices.iter().enumerate().map(|(i, v)| format!("{} {}", i + 1, v.name)).collect::<Vec<_>>().join("\n")));
                }
                let n: usize = arg(args, 2, "voice")?;
                let voice = n.checked_sub(1).and_then(|i| voices.get(i)).ok_or_else(|| format!("voice is 1 to {}", voices.len()))?;
                crate::ui::fm_editor::load_voice(&mut self.project.tracks[t], id, voice, &mut self.session);
                ok(voice.name.clone())
            }
            "impulse" => {
                let (t, d) = self.device(args, 1)?;
                if !d.plays_impulse() {
                    return Err(format!("device {} is no Reverb and no Amp", d.id.0));
                }
                let id = d.id;
                let path = PathBuf::from(args.get(2..).filter(|a| !a.is_empty()).ok_or("missing path")?.join(" "));
                if !path.is_file() {
                    return Err(format!("no file {}", path.display()));
                }
                crate::ui::fx_editor::load_impulse(&mut self.project.tracks[t], id, path);
                self.session.action_label = Some("Load Impulse Response".into());
                ok("")
            }
            "probes-offline" => {
                let seconds: f32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(2.5);
                let (snapshot, _instances) = crate::audio::offline::prepare(&self.project, 48000.0, &mut self.audio.plugins, &mut self.video);
                let mut engine = crate::audio::offline::Offline::new(snapshot, 48000.0, self.session.transport.playhead);
                let (tx, mut rx) = rtrb::RingBuffer::new(1 << 16);
                engine.connect_probes(tx);
                let mut block = vec![0f32; 1024 * 2];
                for _ in 0..(seconds * 48000.0 / 1024.0) as usize {
                    engine.render(&mut block);
                }
                self.session.probes.clear();
                self.session.probes_seen.clear();
                while let Ok((id, p)) = rx.pop() {
                    self.session.probes.entry(id).or_default().push_back(p);
                    *self.session.probes_seen.entry(id).or_default() += 1;
                }
                for h in self.session.probes.values_mut() {
                    while h.len() > crate::audio::PROBE_HISTORY {
                        h.pop_front();
                    }
                }
                ok(self.session.probes.len().to_string())
            }
            "bounce" => {
                self.session.bounce_request = true;
                ok("")
            }
            "clip-view" => {
                self.session.clip_view = match args.get(1).map(String::as_str) {
                    Some("clip") => crate::session::ClipView::Clip,
                    Some("timeline") => crate::session::ClipView::Timeline,
                    _ => return Err("expected clip|timeline".into()),
                };
                self.session.show_view(crate::ui::layout::View::Editor);
                ok("")
            }
            "add-clip" => {
                let t = self.track_index(args, 1)?;
                let kind = match args.get(2).map(String::as_str) {
                    Some("midi") => crate::model::ClipKind::Midi,
                    Some("audio") => crate::model::ClipKind::Audio,
                    Some("video") => crate::model::ClipKind::Video,
                    Some("animation") => crate::model::ClipKind::Animation,
                    _ => return Err("expected midi|audio|video|animation".into()),
                };
                let start: f64 = arg(args, 3, "start")?;
                let length: f64 = arg(args, 4, "length")?;
                if !self.project.tracks[t].takes_clips() {
                    return Err(self.project.tracks[t].no_clips().into());
                }
                let clip = self.project.new_clip(kind, start, length);
                let id = clip.id;
                self.project.tracks[t].clips.push(clip);
                self.project.settle(&[id]);
                ok(id.0.to_string())
            }
            "bank" => {
                let mut out = String::new();
                for e in &self.project.bank {
                    let c = &e.clip;
                    let track = match self.project.track_index(e.track) {
                        Some(t) => format!("track={t} \"{}\"", self.project.tracks[t].name),
                        None => format!("deleted \"{}\"", e.track_name.as_deref().unwrap_or("")),
                    };
                    let what = match &c.content {
                        crate::model::ClipContent::Midi(m) => format!("notes={}", m.notes.len()),
                        crate::model::ClipContent::Audio(m) | crate::model::ClipContent::Video(m) => format!("media={}", m.path.as_ref().map_or("-".into(), |p| p.display().to_string())),
                        crate::model::ClipContent::Animation(d) => format!("frames={}", d.frames.len()),
                    };
                    let _ = writeln!(out, "{} {track} {} \"{}\" length={} follows={} {what}", e.id().0, c.kind().label(), c.name, c.length, e.follows.0);
                }
                ok(out.trim_end().to_string())
            }
            "bank-place" => {
                let entry = Uid(arg(args, 1, "bank entry id")?);
                let track = match args.get(2).map(String::as_str) {
                    Some("new") => None,
                    _ => Some(self.track_index(args, 2)?),
                };
                let beat: f64 = arg(args, 3, "beat")?;
                let id = self.project.place_from_bank(entry, track, beat).ok_or_else(|| format!("no bank entry {}", entry.0))?;
                self.project.settle(&[id]);
                self.session.action_label = Some("Add Clip from Bank".into());
                ok(id.0.to_string())
            }
            "bank-remove" => {
                let ids: Vec<Uid> = (1..args.len()).map(|i| arg(args, i, "bank entry id").map(Uid)).collect::<Result<_, _>>()?;
                if ids.is_empty() {
                    return Err("missing bank entry id".into());
                }
                let removed = self.project.remove_from_bank(&ids);
                if removed == 0 {
                    return Err("no such bank entry".into());
                }
                self.session.action_label = Some("Remove from Clip Bank".into());
                ok(removed.to_string())
            }
            "launcher" => {
                let launch = &self.session.launch;
                let playhead = self.session.transport.playhead;
                let mut out = format!(
                    "quantize={} keys={} window={},{} rows={}",
                    launch.quantize.key(),
                    if launch.keys { "on" } else { "off" },
                    launch.window.0,
                    launch.window.1,
                    self.project.launcher_rows()
                );
                for (column, index) in crate::ui::launcher::columns(&self.project, &self.session.launcher_folded).into_iter().enumerate() {
                    let t = &self.project.tracks[index];
                    let group = match (t.group, self.session.launcher_folded.contains(&t.id)) {
                        (false, _) => "",
                        (true, false) => " group",
                        (true, true) => " group folded",
                    };
                    let _ = write!(out, "\ncolumn {column} track={index} \"{}\"{group}", t.name);
                }
                for slot in &self.project.slots {
                    let Some(index) = self.project.track_index(slot.track) else { continue };
                    let c = &slot.clip;
                    let state = match launch.state(slot.track, slot.row, playhead).0 {
                        crate::launch::State::Idle => "idle",
                        crate::launch::State::Queued => "queued",
                        crate::launch::State::Playing => "playing",
                        crate::launch::State::Recording => "recording",
                        crate::launch::State::Stopping => "stopping",
                    };
                    let _ = write!(out, "\nslot track={index} row={} clip={} {} \"{}\" length={} {state}", slot.row, c.id.0, c.kind().label(), c.name, c.length);
                }
                for q in &launch.queued {
                    let what = q.row.map_or("stop".to_string(), |r| format!("launch row={r}"));
                    let _ = write!(out, "\nqueued track={} {what} at={}", self.project.track_index(q.track).map_or("-".into(), |t| t.to_string()), q.at);
                }
                ok(out)
            }
            "launcher-set" => {
                let track = self.project.tracks[self.track_index(args, 1)?].id;
                let row: usize = arg(args, 2, "row")?;
                let entry = Uid(arg(args, 3, "bank entry id")?);
                self.project.bank_entry(entry).ok_or_else(|| format!("no bank entry {}", entry.0))?;
                let id = self.project.fill_slot(track, row, entry).ok_or("a group's column holds no clips")?;
                self.session.action_label = Some("Fill Slot".into());
                ok(id.0.to_string())
            }
            "launcher-clear" => {
                let track = self.project.tracks[self.track_index(args, 1)?].id;
                let row: usize = arg(args, 2, "row")?;
                if !self.project.clear_slot(track, row) {
                    return Err("the slot is empty".into());
                }
                self.session.action_label = Some("Clear Slot".into());
                ok("")
            }
            "launcher-move" => {
                let from = (self.project.tracks[self.track_index(args, 1)?].id, arg(args, 2, "row")?);
                let to = (self.project.tracks[self.track_index(args, 3)?].id, arg(args, 4, "row")?);
                let copy = match args.get(5).map(String::as_str) {
                    Some("copy") => true,
                    None => false,
                    _ => return Err("expected copy".into()),
                };
                let id = self.project.move_slot(from, to, copy).ok_or("nothing to move there: an empty slot, the same one, or a group's")?;
                self.session.action_label = Some(if copy { "Copy Slot" } else { "Move Slot" }.into());
                ok(id.0.to_string())
            }
            "launcher-rows" => {
                match args.get(1).map(String::as_str) {
                    Some("add") => {
                        self.project.add_launcher_row();
                        self.session.action_label = Some("Add Launcher Row".into());
                    }
                    Some("remove") => {
                        if !self.project.remove_launcher_row() {
                            return Err("the last row stays: one empty row below the last clip, and eight at least".into());
                        }
                        self.session.action_label = Some("Remove Launcher Row".into());
                    }
                    None => {}
                    _ => return Err("expected add|remove".into()),
                }
                ok(self.project.launcher_rows().to_string())
            }
            "launch" => {
                let track = self.project.tracks[self.track_index(args, 1)?].id;
                let row: usize = arg(args, 2, "row")?;
                let launch = &mut self.session.launch;
                let done = match args.get(3).map(String::as_str) {
                    Some("toggle") => launch.toggle(&self.project, &mut self.session.transport, track, row),
                    None => launch.launch(&self.project, &mut self.session.transport, track, row),
                    _ => return Err("expected toggle".into()),
                };
                if !done {
                    return Err("the slot is empty".into());
                }
                let at = launch.queued.iter().rev().find(|q| q.row.is_none_or(|r| r == row)).map_or(0.0, |q| q.at);
                ok(at.to_string())
            }
            "launch-row" => {
                let row: usize = arg(args, 1, "row")?;
                let launched = self.session.launch.launch_row(&self.project, &mut self.session.transport, row);
                if launched == 0 {
                    return Err("the row is empty".into());
                }
                ok(launched.to_string())
            }
            "launcher-stop" => {
                match args.get(1).map(String::as_str) {
                    Some("all") => self.session.launch.stop_all(&self.project, &self.session.transport),
                    _ => {
                        let track = self.project.tracks[self.track_index(args, 1)?].id;
                        self.session.launch.stop(&self.project, &self.session.transport, track);
                    }
                }
                ok("")
            }
            "launcher-fold" => {
                let track = self.project.tracks[self.track_index(args, 1)?].id;
                if !self.project.track(track).is_some_and(|t| t.group) {
                    return Err("not a group".into());
                }
                let folded = &mut self.session.launcher_folded;
                let fold = match args.get(2).map(String::as_str) {
                    Some("on") => true,
                    Some("off") => false,
                    None => !folded.contains(&track),
                    _ => return Err("expected on|off".into()),
                };
                if fold {
                    folded.insert(track);
                } else {
                    folded.remove(&track);
                }
                ok(if fold { "on" } else { "off" })
            }
            "launcher-keys" => {
                match args.get(1).map(String::as_str) {
                    Some("on") => self.session.launch.keys = true,
                    Some("off") => self.session.launch.keys = false,
                    None => {}
                    _ => return Err("expected on|off".into()),
                }
                ok(if self.session.launch.keys { "on" } else { "off" })
            }
            "launcher-quantize" => {
                if let Some(key) = args.get(1) {
                    self.session.launch.quantize = crate::launch::Quantize::from_key(key).ok_or("expected off|beat|bar|2bars|4bars")?;
                }
                ok(self.session.launch.quantize.key())
            }
            "open-clip" => {
                let id = Uid(arg(args, 1, "clip id")?);
                self.project.locate_clip(id).ok_or_else(|| format!("no clip {}", id.0))?;
                self.session.open_clip(&self.project, id, None);
                self.session.selection.clips = [id].into();
                ok("")
            }
            "set-media" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let path = PathBuf::from(args.get(2).ok_or("missing path")?);
                let clip = self.project.clip_mut(id).ok_or_else(|| format!("no clip {}", id.0))?;
                match &mut clip.content {
                    crate::model::ClipContent::Audio(m) | crate::model::ClipContent::Video(m) => m.set_path(path),
                    _ => return Err("not a media clip".into()),
                }
                crate::ui::media::fit_length(&mut self.project, id, &mut self.video);
                self.session.action_label = Some("Set Media".into());
                ok(format!("length={}", self.project.clip(id).map_or(0.0, |c| c.length)))
            }
            "tool" => {
                self.session.tool = args
                    .get(1)
                    .and_then(|t| crate::session::Tool::from_key(t))
                    .ok_or("expected pointer|time|pen|erase|slice")?;
                ok("")
            }
            "select-time" => {
                let start: f64 = arg(args, 1, "start")?;
                let end: f64 = arg(args, 2, "end")?;
                let mut tracks = std::collections::BTreeSet::new();
                for i in 3..args.len() {
                    tracks.insert(self.project.tracks[self.track_index(args, i)?].id);
                }
                self.session.selection.time = Some(crate::session::TimeSelection { start: start.min(end), end: start.max(end) });
                self.session.selection.time_tracks = tracks;
                self.session.selection.time_lanes.clear();
                // Picked slices would take its keys, as in the editor.
                self.session.slices = None;
                ok("")
            }
            "select-lane-time" => {
                let start: f64 = arg(args, 1, "start")?;
                let end: f64 = arg(args, 2, "end")?;
                let mut lanes = std::collections::BTreeSet::new();
                for pair in args[3..].chunks(2) {
                    let lane: usize = arg(pair, 1, "lane index")?;
                    let track = self.lane_track(pair, 0)?;
                    if lane >= track.automation.len() {
                        return Err(format!("track {} has no lane {lane}", track.name));
                    }
                    lanes.insert((track.id, lane));
                }
                if lanes.is_empty() {
                    return Err("expected <track> <lane> pairs".into());
                }
                self.session.selection.time = Some(crate::session::TimeSelection { start: start.min(end), end: start.max(end) });
                self.session.selection.time_lanes = lanes;
                self.session.selection.time_tracks.clear();
                ok("")
            }
            "copy" | "cut" => {
                let board = if command == "cut" {
                    crate::ops::cut(&mut self.project, &mut self.session.selection)
                } else {
                    crate::ops::copy(&self.project, &self.session.selection)
                }
                .ok_or("nothing selected")?;
                let text = board.describe();
                self.session.clipboard = Some(board);
                if command == "cut" {
                    self.session.action_label = Some("Cut".into());
                }
                ok(text)
            }
            "paste" => {
                let board = self.session.clipboard.clone().ok_or("nothing copied")?;
                let at = match args.get(1) {
                    Some(_) => arg(args, 1, "beat")?,
                    None => self.session.selection.time.map_or(self.session.transport.playhead, |t| t.start),
                };
                if board.lanes.is_empty() {
                    if crate::ops::paste(&mut self.project, &mut self.session.selection, &board, at).is_empty() {
                        return Err("nowhere to paste".into());
                    }
                } else if !crate::ops::paste_lanes(&mut self.project, &mut self.session.selection, &board, at) {
                    return Err("select an automation lane to paste into".into());
                }
                self.session.action_label = Some(if board.lanes.is_empty() { "Paste" } else { "Paste Automation" }.into());
                ok("")
            }
            "join" => {
                let label = crate::ops::join_time(&mut self.project, &mut self.session.selection)?;
                self.session.action_label = Some(label.into());
                let made: Vec<String> = self.session.selection.clips.iter().map(|c| c.0.to_string()).collect();
                ok(made.join(" "))
            }
            "delete-time" | "duplicate-time" | "split" | "slice" => {
                let selection = &mut self.session.selection;
                let label = match command {
                    "delete-time" => crate::ops::delete_time(&mut self.project, selection),
                    "duplicate-time" => crate::ops::duplicate_time(&mut self.project, selection),
                    "split" if selection.time.is_some() => crate::ops::split_time(&mut self.project, selection),
                    "split" => crate::ops::split_at_playhead(&mut self.project, selection, self.session.transport.playhead),
                    _ => {
                        let clip = Uid(arg(args, 1, "clip id")?);
                        let at: f64 = arg(args, 2, "beat")?;
                        crate::ops::slice(&mut self.project, selection, Some(clip), at, false)
                    }
                }
                .ok_or("nothing to do")?;
                self.session.action_label = Some(label.into());
                ok(label)
            }
            "clip-range" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let clip = self.project.clip(id).ok_or_else(|| format!("no clip {}", id.0))?;
                let origin = clip.start - clip.offset;
                let sliced = args.last().map(String::as_str) == Some("sliced");
                match args.get(2).map(String::as_str) {
                    // In content beats: as the editor does it with the clip open on its own.
                    Some(what @ ("copy" | "cut" | "duplicate")) => {
                        let (a, b): (f64, f64) = (arg(args, 3, "start")?, arg(args, 4, "end")?);
                        let (start, end) = (origin + a, origin + b);
                        let Some(mut board) = self.project.copy_time(&[id], start, end, View::Alone) else {
                            return Err(format!("clip {} doesn't play {a} to {b} of its content", id.0));
                        };
                        let length = board.length;
                        if what == "duplicate" {
                            if self.project.duplicate_time_in(&[id], start, end, View::Alone, sliced).is_none() {
                                return Err("nothing to duplicate".into());
                            }
                            self.session.action_label = Some(if sliced { "Duplicate Time Sliced" } else { "Duplicate Time" }.into());
                            return Ok(ok(""));
                        }
                        if what == "cut" {
                            board.gone = !sliced;
                            self.project.silence_time(id, start, end, View::Alone, sliced);
                            self.session.selection.prune(&self.project);
                            self.session.action_label = Some(if sliced { "Cut Time Sliced" } else { "Cut Time" }.into());
                        }
                        self.session.range_clipboard = Some(board);
                        return Ok(ok(format!("{length}")));
                    }
                    Some("paste") => {
                        let board = self.session.range_clipboard.clone().ok_or("nothing copied")?;
                        let at: f64 = arg(args, 3, "beat of the content")?;
                        if !self.project.paste_time_into(&board, id, origin + at, sliced) {
                            return Err("nothing to paste here".into());
                        }
                        self.session.action_label = Some(if sliced { "Paste Time Sliced" } else { "Paste Time" }.into());
                    }
                    _ => return Err("expected copy <start> <end> | cut <start> <end> [sliced] | paste <at> [sliced] | duplicate <start> <end> [sliced]".into()),
                }
                ok("")
            }
            "clip-slice" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let clip = self.project.clip_mut(id).ok_or_else(|| format!("no clip {}", id.0))?;
                let slice = |i: usize| -> Result<u32, String> { arg(args, i, "slice id") };
                let slices = clip.content.slices_mut();
                let (label, done) = match args.get(2).map(String::as_str) {
                    None | Some("list") => {
                        let lines: Vec<String> = slices
                            .iter()
                            .map(|s| {
                                let crossfade = slices.crossfade_in(s.id);
                                format!(
                                    "{} start={} length={} source={}{}{}{}",
                                    s.id,
                                    s.start,
                                    s.length,
                                    s.source,
                                    if s.reversed { " reversed" } else { "" },
                                    if s.fade_in > 0.0 || s.fade_out > 0.0 { format!(" fades={}/{}", s.fade_in, s.fade_out) } else { String::new() },
                                    if crossfade > 0.0 { format!(" crossfade={crossfade}") } else { String::new() }
                                )
                            })
                            .collect();
                        return Ok(ok(if lines.is_empty() { "unsliced".into() } else { format!("original {}..{}\n{}", slices.extent.0, slices.extent.1, lines.join("\n")) }));
                    }
                    Some("cut") => ("Slice", clip.cut_slice(arg(args, 3, "beat of the content")?)),
                    Some("remove") => ("Delete Slice", slices.remove(slice(3)?)),
                    Some("move") => ("Move Slice", slices.place(slice(3)?, arg(args, 4, "start")?)),
                    Some("trim") => {
                        let (i, to): (u32, f64) = (slice(3)?, arg(args, 5, "beat")?);
                        let done = match args.get(4).map(String::as_str) {
                            Some("start") => slices.trim_start(i, to),
                            Some("end") => slices.trim_end(i, to),
                            _ => return Err("expected trim <slice> start|end <beat>".into()),
                        };
                        ("Trim Slice", done.is_some())
                    }
                    Some("meet") => ("Trim Slices", slices.move_meeting(slice(3)?, slice(4)?, arg(args, 5, "beat")?).is_some()),
                    Some("slip") => ("Slip Slice", slices.slip(slice(3)?, arg(args, 4, "beat of the original")?).is_some()),
                    Some("duplicate") => ("Duplicate Slice", slices.duplicate(slice(3)?, arg(args, 4, "start")?).is_some()),
                    Some("reverse") => ("Reverse", slices.flip(slice(3)?)),
                    Some("crossfade") => ("Crossfade", slices.crossfade(slice(3)?, slice(4)?, arg(args, 5, "length")?).is_some()),
                    Some("fade") => {
                        let (i, length): (u32, f64) = (slice(3)?, arg(args, 5, "length")?);
                        let done = match args.get(4).map(String::as_str) {
                            Some("in") => slices.set_fades(i, Some(length), None),
                            Some("out") => slices.set_fades(i, None, Some(length)),
                            _ => return Err("expected fade <slice> in|out <length>".into()),
                        };
                        ("Fade", done)
                    }
                    Some("copy") => {
                        let ids: std::collections::BTreeSet<u32> = args[3..].iter().filter_map(|a| a.parse().ok()).collect();
                        self.session.slice_clipboard = clip.copy_slices(&ids);
                        return Ok(ok(self.session.slice_clipboard.slices.len().to_string()));
                    }
                    Some("paste") => {
                        let at: f64 = arg(args, 3, "start")?;
                        ("Paste Slices", !clip.paste_slices(&self.session.slice_clipboard, at).is_empty())
                    }
                    Some("join") => {
                        let ids: Vec<u32> = args[3..].iter().filter_map(|a| a.parse().ok()).collect();
                        let joined = clip.join_slices(&ids).ok_or("those slices can't be joined: fewer than two, or a file's that don't play on from each other")?;
                        self.session.action_label = Some("Join Slices".into());
                        return Ok(ok(joined.to_string()));
                    }
                    Some("unlink") => {
                        slice(3)?;
                        let ids: Vec<u32> = args[3..].iter().filter_map(|a| a.parse().ok()).collect();
                        ("Unlink Slices", clip.unlink_slices(ids))
                    }
                    Some("link") => {
                        let to = slice(3)?;
                        let ids: Vec<u32> = args[4..].iter().filter_map(|a| a.parse().ok()).collect();
                        ("Link Slices", slices.link(to, &ids))
                    }
                    Some("reverse-range") => {
                        clip.reverse_content(arg(args, 3, "start")?, arg(args, 4, "end")?);
                        ("Reverse", true)
                    }
                    Some("clear") => {
                        let any = !slices.is_empty();
                        slices.clear();
                        ("Clear Slices", any)
                    }
                    _ => return Err("expected list | cut <beat> | remove|reverse <slice> | move <slice> <start> | trim <slice> start|end <beat> | slip <slice> <source> | duplicate <slice> <start> | join <slice>... | unlink <slice>... | link <to> <slice>... | crossfade <left> <right> <length> | fade <slice> in|out <length> | copy <slice>... | paste <start> | reverse-range <start> <end> | clear".into()),
                };
                if !done {
                    return Err("nothing to do".into());
                }
                self.session.action_label = Some(label.into());
                ok("")
            }
            "settings" => {
                let c = crate::config::settings();
                let s = &self.project.settings;
                let mut out = format!(
                    "autoplay={} volume={} audio-export={} video-quality={} auto-stretch={} oversampling={} render-oversampling={} metronome={} comping={} count-in={} input-quantize={}\n",
                    c.preview_autoplay,
                    c.preview_volume,
                    c.audio_export.key(),
                    c.video_quality,
                    c.auto_stretch,
                    c.oversampling.key(),
                    c.render_oversampling.key(),
                    s.metronome,
                    s.comping,
                    s.count_in,
                    s.input_quantize
                );
                let _ = writeln!(out, "audio-input={}", c.audio_input.as_deref().unwrap_or("auto"));
                for r in &c.browser_folders {
                    let _ = writeln!(out, "root {}", r.display());
                }
                ok(out.trim_end().to_string())
            }
            "settings-root" => {
                let path = PathBuf::from(args.get(2).ok_or("missing path")?);
                let mut c = crate::config::settings();
                let roots = &mut c.browser_folders;
                match args.get(1).map(String::as_str) {
                    Some("add") if !roots.contains(&path) => roots.push(path),
                    Some("add") => {}
                    Some("remove") => roots.retain(|r| *r != path),
                    _ => return Err("expected add|remove".into()),
                }
                crate::config::set_settings(c);
                ok("")
            }
            "settings-set" => {
                let value = args.get(2).ok_or("missing value")?;
                let s = &mut self.project.settings;
                let mut c = crate::config::settings();
                let on = value == "true" || value == "on";
                match args.get(1).map(String::as_str) {
                    Some("autoplay") => c.preview_autoplay = on,
                    Some("volume") => c.preview_volume = value.parse::<f32>().map_err(|_| "invalid volume")?.clamp(-60.0, 6.0),
                    Some("audio-export") => c.audio_export = crate::model::AudioExport::from_key(value).ok_or("expected wav|flac")?,
                    Some("video-quality") => c.video_quality = value.parse().map_err(|_| "invalid quality")?,
                    Some("auto-stretch") => c.auto_stretch = on,
                    Some("device-params") => c.device_params = crate::config::DeviceParams::from_key(value).ok_or("expected bars|knobs")?,
                    Some("clip-opacity") => c.clip_opacity = (value.parse::<f64>().map_err(|_| "invalid opacity")?.round() / 100.0).clamp(0.0, 1.0),
                    Some("oversampling") => {
                        c.oversampling = crate::config::Oversampling::from_key(value).ok_or("expected off|2x|4x")?;
                        self.audio.set_oversampling(c.oversampling);
                    }
                    Some("render-oversampling") => c.render_oversampling = crate::config::Oversampling::from_key(value).ok_or("expected off|2x|4x")?,
                    Some("name") => c.name = value.clone(),
                    Some("relay") => c.relay = value.clone(),
                    Some("audio-input") => {
                        c.audio_input = (value != "auto").then(|| value.clone());
                        self.audio.set_input_device(c.audio_input.clone());
                    }
                    Some("metronome") => s.metronome = value == "true" || value == "on",
                    Some("comping") => s.comping = value == "true" || value == "on",
                    Some("count-in") => s.count_in = value.parse::<u32>().map_err(|_| "invalid bar count")?.min(4),
                    Some("input-quantize") => s.input_quantize = value == "true" || value == "on",
                    Some("render-format") => s.render_format = crate::render::Format::from_key(value).ok_or("expected mp4|wav|mp3|flac")?.ext().into(),
                    Some("render-height") => s.render_height = value.parse().map_err(|_| "invalid height")?,
                    Some("render-fps") => s.render_fps = value.parse().map_err(|_| "invalid frame rate")?,
                    Some("render-tail") => s.render_tail = value.parse().map_err(|_| "invalid tail")?,
                    _ => return Err("expected autoplay|volume|audio-export|video-quality|auto-stretch|device-params|clip-opacity|oversampling|render-oversampling|name|relay|audio-input|metronome|comping|count-in|input-quantize|render-format|render-height|render-fps|render-tail".into()),
                }
                crate::config::set_settings(c);
                ok("")
            }
            "top-bar" => {
                use crate::ui::transport::BarItem;
                if let Some(key) = args.get(1) {
                    let item = BarItem::from_key(key).ok_or("unknown item")?;
                    match args.get(2).map(String::as_str) {
                        Some("on") => item.set_shown(true),
                        Some("off") => item.set_shown(false),
                        _ => return Err("expected on|off".into()),
                    }
                }
                let settings = crate::config::settings();
                ok(BarItem::ALL.iter().map(|i| format!("{} {}", i.key(), if i.shown(&settings) { "on" } else { "off" })).collect::<Vec<_>>().join("\n"))
            }
            "hints" => {
                match args.get(1).map(String::as_str) {
                    Some("on") => crate::keymap::set_hints(true),
                    Some("off") => crate::keymap::set_hints(false),
                    None => {}
                    _ => return Err("expected on|off".into()),
                }
                ok(if crate::keymap::hints() { "on" } else { "off" })
            }
            "keys" => ok(crate::keymap::specs()
                .iter()
                .map(|s| format!("{} = {}", s.id, crate::keymap::text(s.action)))
                .collect::<Vec<_>>()
                .join("\n")),
            "bind" => {
                let spec = crate::keymap::specs().iter().find(|s| Some(s.id) == args.get(1).map(String::as_str)).ok_or("unknown action")?;
                let binding = crate::keymap::Binding::decode(args.get(2).ok_or("missing combo")?).ok_or("invalid combo")?;
                crate::keymap::assign(spec.action, binding);
                ok(crate::keymap::text(spec.action))
            }
            "unbind-reset" => {
                let action = match args.get(1) {
                    Some(id) => Some(crate::keymap::specs().iter().find(|s| s.id == id.as_str()).ok_or("unknown action")?.action),
                    None => None,
                };
                crate::keymap::reset(action);
                ok("")
            }
            "capture" => {
                let spec = crate::keymap::specs().iter().find(|s| Some(s.id) == args.get(1).map(String::as_str)).ok_or("unknown action")?;
                crate::keymap::begin_capture(spec.action);
                ok("")
            }
            "plugin-folders" => ok(self.session.plugin_paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n")),
            "plugin-folder" => {
                let path = PathBuf::from(args.get(2).ok_or("expected add|remove <path>")?);
                match args.get(1).map(String::as_str) {
                    Some("add") if !self.session.plugin_paths.contains(&path) => self.session.plugin_paths.push(path),
                    Some("add") => {}
                    Some("remove") => self.session.plugin_paths.retain(|p| *p != path),
                    _ => return Err("expected add|remove <path>".into()),
                }
                crate::plugin::scan::save_extra_paths(&self.session.plugin_paths)?;
                self.session.rescan_plugins = true;
                ok("")
            }
            "show-render" => {
                self.session.show_render = args.get(1).map(String::as_str) != Some("off");
                ok("")
            }
            "show-settings" => {
                self.session.show_settings = args.get(1).map(String::as_str) != Some("off");
                ok("")
            }
            "keyboard-midi" => {
                match args.get(1).map(String::as_str) {
                    Some("on") => self.session.keys.on = true,
                    Some("off") => self.session.keys.on = false,
                    None => {}
                    _ => return Err("expected on|off".into()),
                }
                let keys = &self.session.keys;
                ok(format!("{} base={} velocity={}", if keys.on { "on" } else { "off" }, crate::ui::piano_roll::note_name(keys.base), keys.velocity))
            }
            "show-audio" => {
                self.session.show_audio_settings = args.get(1).map(String::as_str) != Some("off");
                ok("")
            }
            "browse" => {
                let mut out = String::new();
                match args.get(1) {
                    None => {
                        for r in &crate::config::settings().browser_folders {
                            let _ = writeln!(out, "dir {}", r.display());
                        }
                    }
                    Some(dir) => {
                        let dir = PathBuf::from(dir);
                        self.browser.refresh(Some(&dir));
                        self.browser.expand(&dir);
                        for (path, is_dir) in self.browser.list(&dir) {
                            let _ = writeln!(out, "{} {}", if is_dir { "dir" } else { "file" }, path.display());
                        }
                    }
                }
                ok(out.trim_end().to_string())
            }
            "preview-file" => {
                let path = PathBuf::from(args.get(1).ok_or("missing path")?);
                let mut preview = crate::session::FilePreview::new(path.clone());
                if crate::config::settings().preview_autoplay {
                    self.session.preview_command = Some(preview.play());
                }
                self.session.preview_file = Some(preview);
                self.browser.selected = Some(path);
                ok("")
            }
            "preview-info" => {
                let p = self.session.preview_file.as_ref().ok_or("no file previewed")?;
                let take = p.take.map_or("finding".to_string(), |t| {
                    format!("found={} speed={:.4} beats={}", t.found.map_or("none".to_string(), crate::model::format_tempo), t.speed, t.beats)
                });
                ok(format!("{} playing={} at={} {take}", p.path.display(), p.playing, p.at.map_or("waiting".to_string(), |a| format!("{a:.3}"))))
            }
            "preview-stop" => {
                if let Some(p) = &mut self.session.preview_file {
                    self.session.preview_command = Some(p.pause());
                }
                if args.get(1).map(String::as_str) == Some("close") {
                    self.session.preview_file = None;
                }
                ok("")
            }
            "import-file" => {
                let track = match args.get(1).map(String::as_str) {
                    Some("new") => None,
                    _ => Some(self.track_index(args, 1)?),
                };
                let beat: f64 = arg(args, 2, "beat")?;
                let path = PathBuf::from(args.get(3).ok_or("missing path")?);
                let id = crate::ui::media::import_file(&mut self.project, &mut self.video, track, beat, &path)?;
                crate::ui::media::queue_auto_stretch(&self.project, &mut self.session, id);
                self.session.action_label = Some("Import File".into());
                ok(format!("{}", id.0))
            }
            "export-clip" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let dir = PathBuf::from(args.get(2).ok_or("missing folder")?);
                self.session.export_requests.push((vec![id], dir));
                ok("queued")
            }
            "exports" => ok(format!("{} running", self.exports.len())),
            "status" => ok(self.session.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()),
            "stretch" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let mode = args.get(2).and_then(|m| crate::model::StretchMode::from_key(m)).ok_or("expected off|repitch|beats|stretch|tonal")?;
                let clip = self.project.clip_mut(id).ok_or("no such clip")?;
                let (crate::model::ClipContent::Audio(m) | crate::model::ClipContent::Video(m)) = &mut clip.content else {
                    return Err("not an audio or video clip".into());
                };
                m.stretch = mode;
                self.session.action_label = Some("Stretch Mode".into());
                ok("")
            }
            "clip-tempo" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let value = args.get(2).ok_or("expected a tempo, song or off")?.clone();
                let song = self.project.tempo;
                let path = match self.project.clip(id).map(|c| &c.content) {
                    Some(crate::model::ClipContent::Audio(m) | crate::model::ClipContent::Video(m)) => m.path.clone(),
                    _ => return Err("not an audio or video clip".into()),
                };
                let tempo = match value.as_str() {
                    "off" => None,
                    "song" => {
                        let path = path.ok_or("the clip has no file")?;
                        let grid = self.video.beat_grid(&path).ok_or("still looking for its tempo; try again")?;
                        let found = crate::model::tempo_of(grid.map(|g| g.bpm), crate::model::named_tempo(&path)).ok_or("no tempo found in the file")?;
                        let duration = self.video.audio(&path).map_or(0.0, |b| b.duration());
                        Some(crate::model::fit_tempo(found, duration, song))
                    }
                    bpm => Some(bpm.parse::<f64>().ok().filter(|t| *t > 1.0).ok_or("invalid tempo")?),
                };
                let clip = self.project.clip_mut(id).ok_or("no such clip")?;
                clip.retime(crate::model::seconds_per_beat(song), |m, _| m.tempo = tempo);
                self.session.action_label = Some(if tempo.is_some() { "Stretch Clip" } else { "Unstretch" }.into());
                ok(tempo.map(crate::model::format_tempo).unwrap_or_default())
            }
            "stretch-clip" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let length: f64 = arg(args, 2, "length")?;
                if length.is_nan() || length <= 0.0 {
                    return Err("invalid length".into());
                }
                let spb = self.project.seconds_per_beat();
                let clip = self.project.clip_mut(id).ok_or("no such clip")?;
                if matches!(clip.content, crate::model::ClipContent::Midi(_)) {
                    return Err("a MIDI clip has nothing to stretch".into());
                }
                clip.stretch_to(length, spb);
                self.session.action_label = Some("Stretch Clip".into());
                ok("")
            }
            "picture" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let mode = args.get(2).and_then(|m| crate::model::PictureMode::from_key(m)).ok_or("expected hold|blend|flow")?;
                let Some(crate::model::ClipContent::Video(m)) = self.project.clip_mut(id).map(|c| &mut c.content) else {
                    return Err("not a video clip".into());
                };
                m.picture = mode;
                self.session.action_label = Some("Picture Mode".into());
                ok("")
            }
            "flow" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let Some(crate::model::ClipContent::Video(m)) = self.project.clip(id).map(|c| &c.content) else {
                    return Err("not a video clip".into());
                };
                let path = m.path.clone().ok_or("clip has no media")?;
                ok(match self.video.flow(&path) {
                    crate::media_cache::Flow::Ready(p) => format!("ready {}", p.display()),
                    crate::media_cache::Flow::Rendering(p) => format!("rendering {:.0}%", p * 100.0),
                    crate::media_cache::Flow::Failed(e) => format!("failed {e}"),
                })
            }
            "beatgrid" | "warp-grid" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let path = match self.project.clip(id).map(|c| &c.content) {
                    Some(crate::model::ClipContent::Audio(m) | crate::model::ClipContent::Video(m)) => m.path.clone().ok_or("clip has no media")?,
                    _ => return Err("not an audio or video clip".into()),
                };
                let grid = self.video.beat_grid(&path).ok_or("still analysing")?.ok_or("no steady tempo found")?;
                let bpb = self.project.beats_per_bar;
                if command == "beatgrid" {
                    let beats: Vec<String> = grid.beats.iter().take(16).map(|b| format!("{b:.4}")).collect();
                    return Ok(ok(format!(
                        "bpm={:.3} steady={} beats={} downbeat={} first: {}",
                        grid.bpm,
                        grid.steady,
                        grid.beats.len(),
                        grid.downbeat(bpb as usize),
                        beats.join(" ")
                    )));
                }
                let spb = self.project.seconds_per_beat();
                let clip = self.project.clip_mut(id).ok_or("no such clip")?;
                clip.retime(spb, |m, origin| m.warp_to_beats(&grid.beats, Some(grid.downbeat(bpb as usize)), grid.bpm, bpb, origin));
                self.session.action_label = Some("Warp to Grid".into());
                ok(format!("{:.2} BPM", grid.bpm))
            }
            "transients" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let path = match self.project.clip(id).map(|c| &c.content) {
                    Some(crate::model::ClipContent::Audio(m) | crate::model::ClipContent::Video(m)) => m.path.clone().ok_or("clip has no media")?,
                    _ => return Err("not an audio or video clip".into()),
                };
                let t = self.video.transients(&path).ok_or("still analysing")?;
                ok(t.iter().map(|t| format!("{t:.4}")).collect::<Vec<_>>().join(" "))
            }
            "quantize" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let strength: f64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1.0);
                let grid = match self.session.snap() {
                    crate::session::Snap::Grid(g) => g,
                    crate::session::Snap::Off => 0.25,
                };
                let spb = self.project.seconds_per_beat();
                let path = match self.project.clip(id).map(|c| &c.content) {
                    Some(crate::model::ClipContent::Audio(m) | crate::model::ClipContent::Video(m)) => m.path.clone().ok_or("clip has no media")?,
                    _ => return Err("not an audio or video clip".into()),
                };
                let t = self.video.transients(&path).ok_or("still analysing")?;
                let clip = self.project.clip_mut(id).ok_or("no such clip")?;
                let end = clip.offset + clip.length;
                let mut n = 0;
                clip.retime(spb, |m, origin| n = m.quantize(&t, end, grid, strength, spb, origin));
                self.session.action_label = Some("Quantize Audio".into());
                ok(format!("{n} markers"))
            }
            "markers" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let (mut out, markers) = match self.project.clip(id).map(|c| &c.content) {
                    Some(crate::model::ClipContent::Audio(m) | crate::model::ClipContent::Video(m)) => {
                        let tempo = m.tempo.map_or("none".to_string(), crate::model::format_tempo);
                        (format!("mode={} picture={} warped={} stretched={} tempo={tempo}\n", m.stretch.key(), m.picture.key(), m.warped(), m.stretched()), &m.markers)
                    }
                    Some(crate::model::ClipContent::Animation(d)) => (format!("warped={}\n", d.warped()), &d.markers),
                    _ => return Err("not an audio, video or animation clip".into()),
                };
                for w in markers {
                    let _ = writeln!(out, "{} beat={:.4} source={:.4}", w.id, w.beat, w.source);
                }
                ok(out.trim_end().to_string())
            }
            "marker-add" | "marker-move" | "marker-remove" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let spb = self.project.seconds_per_beat();
                let clip = self.project.clip_mut(id).filter(|c| matches!(c.kind(), crate::model::ClipKind::Audio | crate::model::ClipKind::Video | crate::model::ClipKind::Animation)).ok_or("not an audio, video or animation clip")?;
                let end = clip.offset + clip.length;
                match args[0].as_str() {
                    "marker-add" => {
                        let marker = clip.content.add_warp_marker(arg(args, 2, "beat")?, end, spb).ok_or("no marker added")?;
                        self.session.action_label = Some("Add Stretch Marker".into());
                        ok(marker.to_string())
                    }
                    "marker-move" => {
                        clip.content.move_warp_marker(arg(args, 2, "marker id")?, arg(args, 3, "beat")?);
                        self.session.action_label = Some("Warp".into());
                        ok("")
                    }
                    _ => {
                        if !clip.content.remove_warp_marker(arg(args, 2, "marker id")?) {
                            return Err("no such marker, or only the two a warp needs".into());
                        }
                        self.session.action_label = Some("Remove Stretch Marker".into());
                        ok("")
                    }
                }
            }
            "snap" => {
                let label = args.get(1).ok_or("missing grid")?;
                let (grid, last) = (self.session.grid, self.session.last_grid);
                self.session.grid = match label.as_str() {
                    "finer" => grid.finer(last),
                    "coarser" => grid.coarser(last),
                    _ => crate::session::Grid::parse(label).ok_or("expected Off|Auto|1/1|1/2|1/4|1/8|1/16|1/32 (D dotted, T triplet: 1/8T)|finer|coarser")?,
                };
                if self.session.grid != crate::session::Grid::Off {
                    self.session.last_grid = self.session.grid;
                }
                ok("")
            }
            "add-track" => {
                let name = args.get(1).cloned().unwrap_or_else(|| self.project.next_track_name());
                let id = self.project.add_track(name);
                self.session.selection.track = Some(id);
                ok(self.project.track_index(id).map_or(String::new(), |i| i.to_string()))
            }
            "add-return" => {
                let id = self.project.add_return(args.get(1).cloned());
                self.session.selection.track = Some(id);
                self.session.action_label = Some("Add Return".into());
                ok(self.project.track_index(id).map_or(String::new(), |i| i.to_string()))
            }
            "remove-track" => {
                let id = self.project.tracks[self.track_index(args, 1)?].id;
                crate::ui::arranger::apply_group_action(&mut self.project, &mut self.session, crate::ui::arranger::GroupAction::Delete(id));
                ok("")
            }
            "send" => {
                let (t, to) = (self.track_index(args, 1)?, self.returned(args, 2)?);
                let mut words = args.iter().skip(3).map(String::as_str).peekable();
                let amount = match words.next_if(|w| !matches!(*w, "pre" | "post")) {
                    Some("off") => Some(crate::model::Param::OFF),
                    Some(db) => Some(db.parse::<f32>().ok().filter(|db| db.is_finite()).ok_or_else(|| format!("expected dB or off, not {db}"))?),
                    None => None,
                };
                let pre = match words.next() {
                    Some("pre") => Some(true),
                    Some("post") => Some(false),
                    Some(other) => return Err(format!("expected pre or post, not {other}")),
                    None => None,
                };
                let send = self.project.tracks[t].send_mut(to).ok_or(NO_SEND)?;
                if let Some(db) = amount {
                    send.amount.value = send.amount.normalize(db);
                }
                send.pre = pre.unwrap_or(send.pre);
                let reply = describe_send(send);
                // What this one closes the way for goes at once, not with the next frame.
                self.project.fit_routing();
                ok(reply)
            }
            "plugins" => {
                let mut out = String::new();
                for (i, p) in self.session.plugin_list.iter().enumerate() {
                    // An Audio Unit is in no file mms knows of; its id says which it is.
                    let place = if p.format == PluginFormat::Au { p.id.clone() } else { p.path.display().to_string() };
                    let _ = writeln!(
                        out,
                        "{i} {} \"{}\" \"{}\" {} {place}",
                        p.format.key(),
                        p.name,
                        p.vendor,
                        if p.instrument { "instrument" } else { "effect" },
                    );
                }
                ok(out.trim_end().to_string())
            }
            "rescan-plugins" => {
                self.session.rescan_plugins = true;
                ok("")
            }
            "add-plugin" => {
                let t = self.track_index(args, 1)?;
                let query = args.get(2).ok_or("missing plugin")?;
                let format = args.get(3).and_then(|f| PluginFormat::from_key(f));
                let info = match query.parse::<usize>() {
                    Ok(i) => self.session.plugin_list.get(i).cloned(),
                    Err(_) => self
                        .session
                        .plugin_list
                        .iter()
                        .find(|p| p.name.eq_ignore_ascii_case(query) && format.is_none_or(|f| f == p.format))
                        .cloned(),
                }
                .ok_or_else(|| format!("no plugin {query}"))?;
                let id = self.project.new_id();
                self.takes(t, info.kind())?;
                let device = self.audio.plugins.create_device(id, &info)?;
                self.project.tracks[t].insert_device(device);
                self.session.selection.track = Some(self.project.tracks[t].id);
                ok(format!("{}", id.0))
            }
            "ofx" => {
                let mut out = String::new();
                for track in &self.project.tracks {
                    let image = self.video.ofx.image(track.id).map(|i| i.2);
                    let message = self.video.ofx.messages().into_iter().find(|m| m.0 == track.id).map(|m| m.1);
                    if image.is_some() || message.is_some() {
                        let _ = writeln!(out, "{}: image={image:?} {}", track.name, message.unwrap_or_default());
                    }
                }
                ok(out.trim_end().to_string())
            }
            "ofx-dump" => {
                let t = self.track_index(args, 1)?;
                let path = PathBuf::from(args.get(2).ok_or("expected an output path")?);
                let (_, pixels, size) = self.video.ofx.image(self.project.tracks[t].id).ok_or("no OFX image for that track")?;
                let image = egui::ColorImage::from_rgba_unmultiplied(size, &pixels);
                crate::control::write_png(&path, &image)?;
                ok(path.display().to_string())
            }
            "set-input" => {
                let (t, d) = self.device(args, 1)?;
                let id = d.id;
                let clip = args.get(2).ok_or("missing input name")?.clone();
                let source = match args.get(3).map(String::as_str) {
                    None | Some("none") => None,
                    Some(_) => Some(self.project.tracks[self.track_index(args, 3)?].id),
                };
                let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("device vanished")?;
                let input = device.inputs.iter_mut().find(|i| i.clip == clip).ok_or_else(|| format!("no input {clip}"))?;
                input.source = source;
                ok("")
            }
            "inputs" => {
                let (_, d) = self.device(args, 1)?;
                let mut out = String::new();
                for i in &d.inputs {
                    let _ = writeln!(out, "{} \"{}\" main={} mask={} optional={} source={}", i.clip, i.label, i.main, i.mask, i.optional, i.source.map_or("-".into(), |s| s.0.to_string()));
                }
                for x in &d.extras {
                    let _ = writeln!(out, "extra {} \"{}\" {} curves={}", x.name, x.label, x.mode, x.curves.len());
                }
                ok(out.trim_end().to_string())
            }
            "add-device" => {
                let t = self.track_index(args, 1)?;
                let name = args.get(2).ok_or("missing device name")?;
                let id = self.project.new_id();
                let device = Device::create(name, id).ok_or_else(|| format!("unknown device {name}"))?;
                match args.get(3).map(String::as_str) {
                    Some("output") => {
                        let branch = self.branch(t, args, 4)?;
                        let track = &mut self.project.tracks[t];
                        let places = track.chain(Some(branch));
                        let kinds: Vec<_> = places.iter().map(|i| track.devices[*i].kind).collect();
                        let end = places.len();
                        if device.output_capacity() > 0 || !crate::model::fits(&kinds, track.chain_kind(Some(branch)), end, device.kind, None) {
                            return Err(nested(track.chain_kind(Some(branch))));
                        }
                        track.insert_in_chain(device, Some(branch), end);
                        self.session.show_output(branch);
                    }
                    Some(other) => return Err(format!("expected output <device> <n>, not {other}")),
                    None => {
                        self.takes(t, device.kind)?;
                        self.project.tracks[t].insert_device(device);
                    }
                }
                ok(format!("{}", id.0))
            }
            "device-chain" => {
                let (t, d) = self.device(args, 1)?;
                let (id, kind, splits) = (d.id, d.kind, d.output_capacity() > 0);
                let track = &self.project.tracks[t];
                let (branch, at) = match args.get(2).map(String::as_str) {
                    Some("main") => (None, 3),
                    Some(_) => {
                        let branch = self.branch(t, args, 2)?;
                        let chain = track.chain_kind(Some(branch));
                        if splits || !chain.takes(kind) {
                            return Err(nested(chain));
                        }
                        (Some(branch), 4)
                    }
                    None => return Err("expected main or <device> <output>".into()),
                };
                let from = track.devices.iter().position(|x| x.id == id).ok_or("no such device")?;
                let places = track.chain(branch);
                let kinds: Vec<_> = places.iter().map(|i| track.devices[*i].kind).collect();
                let own = places.iter().position(|i| *i == from);
                let chain = track.chain_kind(branch);
                let at = match args.get(at) {
                    Some(n) => n.parse::<usize>().ok().filter(|n| *n >= 1).ok_or("positions count from 1")? - 1,
                    // At the end, or for the track's chain the last place its kind fits.
                    None => (0..=places.len()).rev().find(|at| crate::model::fits(&kinds, chain, *at, kind, own)).unwrap_or(places.len()),
                };
                if !crate::model::fits(&kinds, chain, at.min(places.len()), kind, own) {
                    return Err("there it would break the chain's order: note effects, instruments, audio effects, video effects".into());
                }
                let len = places.len();
                self.project.tracks[t].move_to_chain(from, branch, at.min(len));
                if let Some(b) = branch {
                    self.session.show_output(b);
                }
                self.session.action_label = Some("Move Device".into());
                ok("")
            }
            "outputs" => {
                let (t, d) = self.device(args, 1)?;
                let id = d.id;
                let index = self.project.tracks[t].devices.iter().position(|x| x.id == id).ok_or("no such device")?;
                let listed = self.project.tracks[t].listed_outputs(index);
                if listed.is_empty() {
                    return Err("this device has one output".into());
                }
                if let Some(n) = args.get(2) {
                    let output = n.parse::<usize>().ok().filter(|n| listed.iter().any(|o| o.0 + 1 == *n)).ok_or_else(|| format!("outputs here are {}", listed.iter().map(|o| (o.0 + 1).to_string()).collect::<Vec<_>>().join(", ")))? - 1;
                    let branch = crate::model::Branch { source: id, output };
                    match args.get(3).map(String::as_str) {
                        Some("open") => self.session.show_output(branch),
                        Some("close") => {
                            self.session.open_outputs.remove(&branch);
                        }
                        _ => return Err("expected open|close".into()),
                    }
                    return Ok(ok(""));
                }
                let track = &self.project.tracks[t];
                let mut out = String::new();
                for (output, name, on) in listed {
                    let branch = crate::model::Branch { source: id, output };
                    let chain: Vec<String> = track.chain(Some(branch)).iter().map(|i| format!("{} {}", track.devices[*i].id.0, track.devices[*i].name)).collect();
                    let open = if self.session.open_outputs.contains(&branch) { " open" } else { "" };
                    let off = if on { "" } else { " off" };
                    let _ = writeln!(out, "output {} \"{name}\"{off}{open}: {}", output + 1, chain.join(", "));
                }
                ok(out.trim_end().to_string())
            }
            "device-fold" => {
                let (t, d) = self.device(args, 1)?;
                let id = d.id;
                let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("no such device")?;
                if let Some(what) = args.get(2) {
                    let set = match what.as_str() {
                        "device" => &mut device.folded,
                        "modulators" => &mut device.modulators_folded,
                        _ => return Err("expected device|modulators".into()),
                    };
                    *set = match args.get(3).map(String::as_str) {
                        Some("on") => true,
                        Some("off") => false,
                        _ => return Err("expected on|off".into()),
                    };
                }
                let on = |b: bool| if b { "on" } else { "off" };
                ok(format!("device={} modulators={}", on(device.folded), on(device.modulators_folded)))
            }
            "device-enable" => {
                let (t, d) = self.device(args, 1)?;
                let id = d.id;
                let on = match args.get(2).map(String::as_str) {
                    Some("on") => true,
                    Some("off") => false,
                    _ => return Err("expected on or off".into()),
                };
                let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("device vanished")?;
                device.enabled = on;
                ok("")
            }
            "ofx-hosts" => {
                let mut out = String::new();
                for (id, status) in crate::ofx::statuses() {
                    let name = self.project.tracks.iter().flat_map(|t| &t.devices).find(|d| d.id == id).map_or("?", |d| d.name.as_str());
                    let _ = writeln!(out, "{} \"{name}\" {status:?}", id.0);
                }
                ok(out.trim_end().to_string())
            }
            "sidechain" => {
                let (_, d) = self.device(args, 1)?;
                let (id, current) = (d.id, d.sidechain);
                if !d.takes_key() && !d.draws_sound() {
                    return Err(format!("{} takes no sidechain", d.name));
                }
                if args.len() == 2 {
                    return Ok(ok(current.map_or("none".into(), |key| self.source_text(key))));
                }
                let key = self.source_or_none(args, 2)?;
                self.project.set_key(id, key)?;
                self.session.action_label = Some("Sidechain".into());
                ok(key.map_or("none".into(), |key| self.source_text(key)))
            }
            "track-invert" => {
                let t = self.track_index(args, 1)?;
                let track = &mut self.project.tracks[t];
                track.invert = match args.get(2).map(String::as_str) {
                    Some("on") => true,
                    Some("off") => false,
                    None => !track.invert,
                    _ => return Err("expected on|off".into()),
                };
                self.session.action_label = Some(if track.invert { "Invert Phase" } else { "Phase Normal" }.into());
                ok(if track.invert { "inverted" } else { "normal" })
            }
            "track-arm" => {
                let t = self.track_index(args, 1)?;
                let track = &mut self.project.tracks[t];
                if !track.takes_clips() {
                    return Err(track.no_clips().into());
                }
                track.arm = match args.get(2).map(String::as_str) {
                    Some("on") => true,
                    Some("off") => false,
                    None => !track.arm,
                    _ => return Err("expected on|off".into()),
                };
                self.session.action_label = Some(if track.arm { "Arm" } else { "Disarm" }.into());
                ok(if track.arm { "armed" } else { "disarmed" })
            }
            "track-input" => {
                use crate::model::TrackInput;
                let t = self.track_index(args, 1)?;
                match args.get(2).map(String::as_str) {
                    None => {}
                    Some(key) => {
                        let input = if key == "from" { Some(TrackInput::Source(self.source(args, 3)?)) } else { TrackInput::from_key(key) };
                        self.project.set_input(t, input.ok_or("expected none, a channel from 1, two channels side by side (1+2), system or from <source>")?)?;
                        self.session.action_label = Some("Track Input".into());
                    }
                }
                ok(match self.project.tracks[t].input {
                    TrackInput::Source(source) => self.source_text(source),
                    input => input.key(),
                })
            }
            "audio-sources" => {
                let outlets = match args.get(1) {
                    Some(_) => self.project.input_sources(self.track_index(args, 1)?),
                    None => self.project.outlets(),
                };
                let mut all = Vec::new();
                let mut next: Vec<(Vec<String>, crate::model::Outlet)> = outlets.into_iter().rev().map(|o| (Vec::new(), o)).collect();
                while let Some((mut names, outlet)) = next.pop() {
                    names.push(outlet.name);
                    all.push(source_text(outlet.source, &names));
                    next.extend(outlet.within.into_iter().rev().map(|o| (names.clone(), o)));
                }
                ok(all.join("\n"))
            }
            "track-monitor" => {
                let t = self.track_index(args, 1)?;
                let track = &mut self.project.tracks[t];
                let Some(key) = args.get(2) else { return Ok(ok(track.monitor.key())) };
                track.monitor = crate::model::Monitor::from_key(key).ok_or("expected auto|in|off")?;
                self.session.action_label = Some("Monitoring".into());
                ok(track.monitor.key())
            }
            "audio-inputs" => {
                let inputs = self.audio.inputs();
                let mut out = String::new();
                let _ = writeln!(out, "device={} channels={} open={}", inputs.device.as_deref().unwrap_or("-"), inputs.channels, inputs.open);
                if let Some(e) = &inputs.error {
                    let _ = writeln!(out, "error {e}");
                }
                if inputs.silent {
                    let _ = writeln!(out, "silent {}", crate::audio::silence_hint(false));
                }
                let _ = writeln!(
                    out,
                    "system={}",
                    match &inputs.system {
                        Ok(()) if inputs.system_open => "open".to_string(),
                        Ok(()) => "available".to_string(),
                        Err(e) => format!("unavailable ({e})"),
                    }
                );
                if inputs.system_silent {
                    let _ = writeln!(out, "system-silent {}", crate::audio::silence_hint(true));
                }
                let channels = if inputs.device.is_some() { inputs.channels } else { 0 };
                let choices: Vec<String> = crate::model::TrackInput::choices(channels, inputs.system.is_ok()).iter().map(|i| i.key()).collect();
                let _ = write!(out, "choices {}", choices.join(" "));
                ok(out)
            }
            "track-process" => {
                let t = self.track_index(args, 1)?;
                self.project.tracks[t].own_process = match args.get(2).map(String::as_str) {
                    Some("own") => true,
                    Some("shared") => false,
                    _ => return Err("expected own|shared".into()),
                };
                ok("")
            }
            "plugin-process" => {
                let plugin = self.device(args, 1)?.1.plugin.clone().ok_or("not a plugin")?;
                let own = match args.get(2).map(String::as_str) {
                    Some("own") => true,
                    Some("shared") => false,
                    _ => return Err("expected own|shared".into()),
                };
                crate::plugin::set_isolated(&plugin, own);
                ok("")
            }
            "plugin-reload" => {
                let id = self.device(args, 1)?.1.id;
                self.audio.plugins.reload(id);
                ok("")
            }
            "ofx-restart" => {
                let id = self.device(args, 1)?.1.id;
                crate::ofx::restart(id);
                ok("")
            }
            "remove-device" => {
                let (t, d) = self.device(args, 1)?;
                let id = d.id;
                self.project.tracks[t].remove_device(id);
                self.session.selection.prune(&self.project);
                ok("")
            }
            "select-devices" => {
                let mut picked = std::collections::BTreeSet::new();
                let mut on = None;
                for i in 1..args.len() {
                    let (t, d) = self.device(args, i)?;
                    if on.is_some_and(|o| o != t) {
                        return Err("the devices picked are all on one track".into());
                    }
                    on = Some(t);
                    picked.insert(d.id);
                }
                self.session.selection.devices = picked;
                if let Some(t) = on {
                    self.session.selection.track = Some(self.project.tracks[t].id);
                }
                ok("")
            }
            "copy-devices" | "cut-devices" => {
                let picked = &self.session.selection.devices;
                let track = self.project.tracks.iter().find(|t| t.devices.iter().any(|d| picked.contains(&d.id))).map(|t| t.id).ok_or("no devices selected (select-devices)")?;
                let board = crate::ui::devices::copy(&self.project, track, &self.session.selection, &mut self.audio.plugins).ok_or("no devices selected")?;
                let names = board.names().join(", ");
                self.session.device_clipboard = Some(board);
                if command == "cut-devices" {
                    let n = crate::ui::devices::remove_picked(&mut self.project, &mut self.session, track);
                    self.session.action_label = Some(crate::ui::devices::counted("Cut", n));
                }
                ok(names)
            }
            "paste-devices" => {
                let t = self.track_index(args, 1)?;
                let after = match args.get(2).map(String::as_str) {
                    None => None,
                    Some("after") => {
                        let (at, d) = self.device(args, 3)?;
                        if at != t {
                            return Err("that device is on another track".into());
                        }
                        Some(d.id)
                    }
                    Some(other) => return Err(format!("expected after <device>, not {other}")),
                };
                let track = self.project.tracks[t].id;
                let made = crate::ui::devices::paste(&mut self.project, &mut self.session, track, after)?;
                ok(made.iter().map(|id| id.0.to_string()).collect::<Vec<_>>().join(" "))
            }
            "editor" => {
                let (t, d) = self.device(args, 1)?;
                if d.plugin.is_none() && crate::ui::synth_editor::has_editor(d) {
                    let id = d.id;
                    if args.get(2).map(String::as_str) == Some("close") {
                        self.session.synth_editors.remove(&id);
                    } else {
                        self.session.synth_editors.insert(id);
                    }
                    return Ok(ok(""));
                }
                let (id, title) = (d.id, format!("{} — {}", d.name, self.project.tracks[t].name));
                match args.get(2).map(String::as_str) {
                    Some("close") => self.audio.plugins.close_editor(id),
                    _ => self.audio.plugins.open_editor(id, &title)?,
                }
                ok("")
            }
            "params" => {
                let (_, d) = self.device(args, 1)?;
                let filter = args.get(2).map(|f| f.to_lowercase());
                let mut out = String::new();
                for (i, p) in d.params.iter().enumerate() {
                    if filter.as_ref().is_some_and(|f| !p.name.to_lowercase().contains(f)) {
                        continue;
                    }
                    let _ = writeln!(out, "{i} id={} \"{}\" {:.4} {}", p.id, p.name, p.value, p.format(p.value));
                }
                ok(out.trim_end().to_string())
            }
            "pattern" => {
                use crate::model::pattern::{Pattern, Play, Row, Step, note_name, parse_note};
                let (t, d) = self.device(args, 1)?;
                let (id, arpeggio) = (d.id, d.name == "Arpeggiator");
                let mut pattern = d.pattern.ok_or("this device plays no pattern")?;
                let index = |i: usize| -> Result<usize, String> {
                    let n: usize = arg(args, i, "step")?;
                    if n < crate::model::Pattern::MAX { Ok(n) } else { Err(format!("steps count from 0 to {}", crate::model::Pattern::MAX - 1)) }
                };
                let on = |i: usize| -> Result<bool, String> {
                    match args.get(i).map(String::as_str) {
                        Some("on") => Ok(true),
                        Some("off") => Ok(false),
                        _ => Err("expected on|off".into()),
                    }
                };
                match args.get(2).map(String::as_str) {
                    None | Some("list") => {
                        let mut out = format!("length={}", pattern.length);
                        for (i, step) in pattern.playing().iter().enumerate() {
                            if arpeggio {
                                let _ = write!(out, "\n{i} {} {:+} velocity={} ratchet={}", step.play.key(), step.semitones(), step.velocity, step.ratchet);
                                continue;
                            }
                            let _ = write!(out, "\n{i} {} {}", note_name(step.note), step.play.key());
                            for (flag, name) in [(step.accent, " accent"), (step.slide, " slide")] {
                                if flag {
                                    out.push_str(name);
                                }
                            }
                        }
                        return Ok(ok(out));
                    }
                    Some("length") => pattern.set_length(arg(args, 3, "length")?),
                    Some("step") => {
                        let i = index(3)?;
                        let what = args.get(4).ok_or("expected a note, rest or tie")?;
                        match Play::from_key(what) {
                            Some(play) if play != Play::Note || arpeggio => pattern.steps[i].play = play,
                            _ if arpeggio => return Err("expected note, rest or tie".into()),
                            _ => {
                                let note = parse_note(what).ok_or_else(|| format!("{what} is not a note"))?;
                                let flag = |name: &str| args[5..].iter().any(|a| a == name);
                                pattern.steps[i] = Step { accent: flag("accent"), slide: flag("slide"), ..Step::note(note) };
                            }
                        }
                    }
                    Some("accent") => {
                        let i = index(3)?;
                        pattern.steps[i].accent = on(4)?;
                    }
                    Some("slide") => {
                        let i = index(3)?;
                        pattern.steps[i].slide = on(4)?;
                    }
                    Some("velocity") => {
                        let i = index(3)?;
                        pattern.steps[i].velocity = arg::<u8>(args, 4, "percent")?.clamp(1, Step::HARDEST);
                    }
                    Some("ratchet") => {
                        let i = index(3)?;
                        pattern.steps[i].ratchet = arg::<u8>(args, 4, "times")?.clamp(1, Step::MOST_RATCHET);
                    }
                    Some("semitones") => {
                        let i = index(3)?;
                        pattern.steps[i].set_semitones(arg(args, 4, "semitones")?);
                    }
                    Some("clear") if arpeggio => pattern = Pattern { length: pattern.length, ..Pattern::even() },
                    Some("clear") => pattern.clear(),
                    Some("random") => {
                        let seed = args.get(3).and_then(|s| s.parse().ok()).unwrap_or_else(crate::model::pattern::fresh_seed);
                        if arpeggio { pattern.vary(seed) } else { pattern.randomize(seed) }
                    }
                    Some("double") => pattern.double(),
                    Some("shift") => pattern.shift(arg(args, 3, "steps")?),
                    Some("transpose") => pattern.transpose(arg(args, 3, "semitones")?),
                    Some(other) => return Err(format!("unknown pattern action {other}")),
                }
                let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("no such device")?;
                device.pattern = Some(pattern);
                self.session.action_label = Some("Edit Pattern".into());
                ok("")
            }
            "sampler" => {
                use crate::file::sampler as written;
                use crate::model::pattern::{note_name, parse_note};
                use crate::model::sampler::{self as sm, Cuts};
                let (_, d) = self.device(args, 1)?;
                let id = d.id;
                let mut sampler = d.sampler.clone().ok_or("this device has no zones")?;
                let rest = args.get(3..).unwrap_or_default();
                let path = || rest.first().map(|_| PathBuf::from(rest.join(" "))).ok_or_else(|| "missing path".to_string());
                let key = |text: &str| parse_note(text).ok_or_else(|| format!("{text} is no key: C1 or 36"));
                let ids = || rest.iter().map(|n| n.parse::<u32>().ok().filter(|n| sampler.zone(*n).is_some()).ok_or_else(|| format!("no zone {n}"))).collect::<Result<Vec<_>, _>>();
                let mut label = "Edit Slices";
                match args.get(2).map(String::as_str) {
                    None | Some("list") => {
                        let mut out = format!("plays {}", if sampler.slices { "slices" } else { "zones" });
                        let going = self.session.sampler_asked.iter().chain(&self.session.sampler_loading).filter(|a| a.device == id).count();
                        let waiting = crate::audio::sampler::waiting(&sampler, &mut self.video);
                        if going + waiting > 0 {
                            let _ = write!(out, "\nloading {}", going + waiting);
                        }
                        for z in &sampler.zones {
                            let settings: Vec<String> = written::settings(z).into_iter().skip(1).map(|(k, v)| format!("{k}={}", v.replace(' ', ","))).collect();
                            let missing = z.media.as_ref().and_then(|m| m.path.as_deref()).and_then(|p| self.video.sample_error(p)).map_or(String::new(), |e| format!(" ({e})"));
                            let _ = write!(out, "\nzone {} {} {}{missing}", z.id, z.name(), settings.join(" "));
                        }
                        let s = &sampler.slicing;
                        if let Some(file) = s.media.as_ref().and_then(|m| m.path.as_deref()) {
                            let _ = write!(out, "\nloop {} cut={} sensitivity={} parts={} first={} whole={}", file.display(), s.cuts.key(), s.sensitivity, s.parts, note_name(s.first), s.whole);
                            for (n, [start, end]) in crate::audio::sampler::cuts(s, &mut self.video).into_iter().enumerate() {
                                let _ = write!(out, "\nslice {} {start:.4} {end:.4}", note_name(s.first.saturating_add(n as u8)));
                            }
                        }
                        return Ok(ok(out));
                    }
                    Some(plays @ ("zones" | "slices")) => {
                        sampler.slices = plays == "slices";
                        label = if sampler.slices { "Play Slices" } else { "Play Zones" };
                    }
                    Some("add" | "import") => {
                        let (paths, on) = match rest.iter().position(|a| a == "on") {
                            Some(at) => (&rest[..at], Some(key(rest.get(at + 1).map_or("", String::as_str))?)),
                            None => (rest, None),
                        };
                        // One path may have spaces in it.
                        let whole = PathBuf::from(paths.join(" "));
                        let paths: Vec<PathBuf> = if whole.exists() { vec![whole] } else { paths.iter().map(PathBuf::from).collect() };
                        if paths.is_empty() {
                            return Err("missing path".into());
                        }
                        if let Some(missing) = paths.iter().find(|p| !p.exists()) {
                            return Err(format!("{} not found", missing.display()));
                        }
                        self.session.sampler_asked.push(crate::sampling::Asked { device: id, paths, key: on });
                        return Ok(ok("loading"));
                    }
                    Some("zone") => {
                        let n: u32 = arg(args, 3, "zone")?;
                        let zone = sampler.zone_mut(n).ok_or_else(|| format!("no zone {n}"))?;
                        if rest.len() < 2 {
                            return Ok(ok(written::settings(zone).iter().map(|(k, v)| format!("{k}={}", v.replace(' ', ","))).collect::<Vec<_>>().join("\n")));
                        }
                        let setting = rest[1..].join(" ");
                        if let Some(file) = setting.strip_prefix("sample=") {
                            let mut media = crate::model::MediaRef::default();
                            media.set_path(PathBuf::from(file));
                            zone.media = Some(media);
                        } else {
                            for setting in &rest[1..] {
                                let (name, value) = setting.split_once('=').ok_or_else(|| format!("expected <setting>=<value>, not {setting}"))?;
                                let value = match name {
                                    "root" | "keys" if !value.is_empty() => value.split(',').map(|k| key(k).map(|k| k.to_string())).collect::<Result<Vec<_>, _>>()?.join(" "),
                                    _ => value.replace(',', " "),
                                };
                                written::set(zone, name, Some(value.as_str()).filter(|v| !v.is_empty()))?;
                            }
                        }
                        label = "Edit Zone";
                    }
                    Some("duplicate") => {
                        let copies: Vec<sm::Zone> = ids()?.iter().filter_map(|n| sampler.zone(*n).cloned()).collect();
                        let given: Vec<String> = sampler.add(copies).iter().map(u32::to_string).collect();
                        self.set_sampler(id, sampler, "Duplicate Zone")?;
                        return Ok(ok(given.join(" ")));
                    }
                    Some("remove") => {
                        let gone = ids()?;
                        sampler.zones.retain(|z| !gone.contains(&z.id));
                        label = if gone.len() == 1 { "Delete Zone" } else { "Delete Zones" };
                    }
                    Some("clear") => {
                        sampler.zones.clear();
                        label = "Delete Zones";
                    }
                    Some("slice") => {
                        let path = path()?;
                        if !path.is_file() {
                            return Err(format!("{} not found", path.display()));
                        }
                        sampler.slice(path);
                        label = "Load Loop";
                    }
                    Some("cut") => {
                        sampler.slicing.cuts = rest.first().and_then(|c| Cuts::from_key(c)).ok_or("expected hits|equal|hand")?;
                        if rest.len() > 1 {
                            sampler.slicing.hand = rest[1..].iter().map(|t| t.parse::<f64>().ok().filter(|t| t.is_finite() && *t >= 0.0).ok_or_else(|| format!("{t} is no time"))).collect::<Result<_, _>>()?;
                        }
                    }
                    Some("sensitivity") => sampler.slicing.sensitivity = arg::<f32>(args, 3, "sensitivity")?.clamp(0.0, 1.0),
                    Some("parts") => sampler.slicing.parts = arg::<usize>(args, 3, "parts")?.clamp(1, sm::MOST_SLICES),
                    Some("first") => sampler.slicing.first = key(rest.first().map_or("", String::as_str))?,
                    Some("whole") => sampler.slicing.whole = rest.first().map(String::as_str) == Some("on"),
                    Some(other) => return Err(format!("unknown sampler action {other}")),
                }
                self.set_sampler(id, sampler, label)?;
                ok("")
            }
            "kit" => {
                use crate::model::drum_machine::{self as dm, Source};
                use crate::model::pattern::{Row, note_name, parse_note};
                let (t, d) = self.device(args, 1)?;
                let id = d.id;
                let mut kit = d.kit.clone().ok_or("this device has no kit")?;
                let number = |i: usize, most: usize, what: &str| -> Result<usize, String> {
                    let n: usize = arg(args, i, what)?;
                    if (1..=most).contains(&n) { Ok(n - 1) } else { Err(format!("{what}s count from 1 to {most}")) }
                };
                let note = |i: usize| -> Result<u8, String> { args.get(i).and_then(|n| parse_note(n)).ok_or_else(|| "expected a note: C1 or 36".to_string()) };
                let rest = |i: usize| -> Result<String, String> { (args.len() > i).then(|| args[i..].join(" ")).ok_or_else(|| "missing value".to_string()) };
                let mut label = "Edit Kit";
                let mut missing: Vec<PathBuf> = Vec::new();
                match args.get(2).map(String::as_str) {
                    None | Some("list") => {
                        let mut out = String::new();
                        for (i, p) in kit.pads.iter().enumerate() {
                            let _ = writeln!(out, "pad {} {} {} {} choke={}", i + 1, note_name(p.note), p.source.key(), p.name, p.choke);
                        }
                        for (i, p) in kit.patterns.iter().enumerate() {
                            let rows = (0..dm::PADS).filter(|pad| p.steps[*pad][..p.length].iter().any(|l| *l > 0)).count();
                            let _ = writeln!(out, "pattern {} {} length={} rows={rows}", i + 1, note_name(p.note), p.length);
                        }
                        return Ok(ok(out.trim_end().to_string()));
                    }
                    Some("pad") => {
                        let pad = number(3, dm::PADS, "pad")?;
                        if args.get(4).map(String::as_str) == Some("editor") {
                            // Opening the pad's sound in its synth's editor changes nothing of the kit.
                            dm::source_device(kit.pads[pad].source).ok_or("a sample pad has no synth editor")?;
                            if args.get(5).map(String::as_str) == Some("close") {
                                self.session.pad_editors.remove(&(id, pad));
                            } else {
                                self.session.pad_editors.insert((id, pad));
                            }
                            return Ok(ok(""));
                        }
                        let p = &mut kit.pads[pad];
                        match args.get(4).map(String::as_str) {
                            Some("name") => p.name = rest(5)?,
                            Some("note") => p.note = note(5)?,
                            Some("source") => p.source = args.get(5).and_then(|s| Source::from_key(s)).ok_or("expected synth|kick|sample")?,
                            Some("choke") => p.choke = arg::<u8>(args, 5, "choke group")?.min(4),
                            Some("set") => {
                                let name = args.get(5).ok_or("missing parameter name")?;
                                let value: f32 = arg(args, 6, "value")?;
                                let mut params = p.params(p.source);
                                let param = params.iter_mut().find(|x| x.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("{} has no {name}", p.source.label()))?;
                                param.value = param.normalize(value);
                                p.set_params(p.source, &params);
                            }
                            Some("preset") => {
                                let device = dm::source_device(p.source).ok_or("a sample pad takes a sample, not a preset")?;
                                let wanted = rest(5)?;
                                let preset = crate::presets::find(device, crate::model::DeviceKind::Instrument, &wanted).ok_or_else(|| format!("no {device} preset {wanted}"))?;
                                p.take_preset(&preset);
                                // A kick's click is the pad's sample.
                                if p.source == Source::Kick
                                    && let Some(slot) = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).and_then(|d| d.samples.get_mut(pad))
                                {
                                    *slot = preset.first_sample();
                                }
                                missing = preset.missing_samples();
                                label = "Load Pad Sound";
                            }
                            Some("sample") => {
                                let path = PathBuf::from(rest(5)?);
                                p.source = Source::Sample;
                                let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("no such device")?;
                                let mut media = crate::model::MediaRef::default();
                                media.set_path(path);
                                device.samples[pad] = Some(media);
                                label = "Load Sample";
                            }
                            _ => return Err("expected name|note|source|choke|set|preset|sample".into()),
                        }
                    }
                    Some("pattern") => {
                        if args.get(3).map(String::as_str) == Some("add") {
                            let i = kit.add_pattern(None).ok_or_else(|| format!("a kit has at most {} patterns", dm::PATTERNS))?;
                            let reply = format!("pattern {} {}", i + 1, note_name(kit.patterns[i].note));
                            let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("no such device")?;
                            device.kit = Some(kit);
                            self.session.action_label = Some("New Pattern".into());
                            return Ok(ok(reply));
                        }
                        let i = number(3, kit.patterns.len(), "pattern")?;
                        match args.get(4).map(String::as_str) {
                            // Playing it from the editor holds its note on the track, changing nothing of the kit.
                            Some("play") => {
                                self.session.synth_editors.insert(id);
                                self.session.editor_focus = Some(id);
                                self.session.pattern_play = Some((id, i));
                                return Ok(ok(""));
                            }
                            Some("stop") => {
                                self.session.pattern_play = None;
                                return Ok(ok(""));
                            }
                            Some("duplicate") => {
                                let copy = kit.add_pattern(Some(i)).ok_or_else(|| format!("a kit has at most {} patterns", dm::PATTERNS))?;
                                let reply = format!("pattern {} {}", copy + 1, note_name(kit.patterns[copy].note));
                                let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("no such device")?;
                                device.kit = Some(kit);
                                self.session.action_label = Some("Duplicate Pattern".into());
                                return Ok(ok(reply));
                            }
                            Some("remove") => {
                                kit.patterns.remove(i);
                                if self.session.pattern_play.is_some_and(|(d, p)| d == id && p >= i) {
                                    self.session.pattern_play = None;
                                }
                                let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("no such device")?;
                                device.kit = Some(kit);
                                self.session.action_label = Some("Delete Pattern".into());
                                return Ok(ok(""));
                            }
                            _ => {}
                        }
                        let p = &mut kit.patterns[i];
                        match args.get(4).map(String::as_str) {
                            None | Some("list") => {
                                let mut out = format!("pattern {} {} length={}", i + 1, note_name(p.note), p.length);
                                for (pad, name) in kit.pads.iter().enumerate().map(|(n, x)| (n, &x.name)) {
                                    let line = p.line(pad);
                                    if line.chars().any(|c| c != '.') {
                                        let _ = write!(out, "\n{:>2} {line} {name}", pad + 1);
                                    }
                                }
                                return Ok(ok(out));
                            }
                            Some("note") => p.note = note(5)?,
                            Some("length") => p.set_length(arg(args, 5, "length")?),
                            Some("line") => {
                                let pad = number(5, dm::PADS, "pad")?;
                                p.steps[pad] = [0; dm::MAX_STEPS];
                                p.set_line(pad, args.get(6).ok_or("missing steps like x...x...")?);
                            }
                            Some("step") => {
                                let pad = number(5, dm::PADS, "pad")?;
                                let step = number(6, dm::MAX_STEPS, "step")?;
                                let level = args.get(7).and_then(|s| s.chars().next()).ok_or("expected . o x or X")?;
                                p.steps[pad][step] = dm::level_of(level);
                            }
                            Some("clear") => p.steps = [[0; dm::MAX_STEPS]; dm::PADS],
                            Some("double") => p.double(),
                            _ => return Err("expected list|note|length|line|step|clear|double|duplicate|remove|play|stop".into()),
                        }
                        label = "Edit Pattern";
                    }
                    Some(other) => return Err(format!("unknown kit action {other}")),
                }
                let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("no such device")?;
                device.kit = Some(kit);
                self.session.action_label = Some(label.into());
                let missing: Vec<String> = missing.iter().map(|p| p.display().to_string()).collect();
                ok(if missing.is_empty() { String::new() } else { format!("samples not found: {}", missing.join(", ")) })
            }
            "preset" => {
                let (t, d) = self.device(args, 1)?;
                if !crate::presets::supported(d) {
                    return Err(if d.plugin.is_some() { "a plugin keeps its own presets" } else { "it has nothing to set" }.into());
                }
                let (id, name, kind) = (d.id, d.name.clone(), d.kind);
                let preset_name = || -> Result<String, String> { (args.len() > 3).then(|| args[3..].join(" ")).ok_or_else(|| "missing preset name".to_string()) };
                match args.get(2).map(String::as_str) {
                    None | Some("list") => {
                        let on = |p: &crate::presets::Preset| if d.preset.as_deref() == Some(p.name.as_str()) { "* " } else { "  " };
                        let mut lines: Vec<String> = crate::presets::list(&name, kind).iter().map(|p| match &p.path {
                            Some(path) => format!("{}{} (yours, {})", on(p), p.name, path.display()),
                            None => format!("{}{} (built in)", on(p), p.name),
                        }).collect();
                        if d.preset.is_some() && crate::presets::edited(d) {
                            lines.push("(edited since)".into());
                        }
                        return Ok(ok(lines.join("\n")));
                    }
                    Some(way @ ("next" | "previous")) => {
                        let preset = crate::presets::step(d, if way == "next" { 1 } else { -1 }).ok_or_else(|| format!("{name} has no presets"))?;
                        let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("no such device")?;
                        preset.apply(device);
                        self.session.action_label = Some(format!("Load Preset {}", preset.name));
                        return Ok(ok(preset.name.clone()));
                    }
                    Some("load") => {
                        let wanted = preset_name()?;
                        let preset = crate::presets::find(&name, kind, &wanted).ok_or_else(|| format!("no preset {wanted} for {name}"))?;
                        let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).ok_or("no such device")?;
                        let unknown = preset.apply(device);
                        self.session.action_label = Some(format!("Load Preset {}", preset.name));
                        let mut notes = Vec::new();
                        if !unknown.is_empty() {
                            notes.push(format!("not on this device: {}", unknown.join(", ")));
                        }
                        let missing: Vec<String> = preset.missing_samples().iter().map(|p| p.display().to_string()).collect();
                        if !missing.is_empty() {
                            notes.push(format!("samples not found: {}", missing.join(", ")));
                        }
                        return Ok(ok(notes.join("\n")));
                    }
                    Some("save") => {
                        let wanted = preset_name()?;
                        let path = crate::presets::save(d, &wanted)?;
                        if let Some(device) = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id) {
                            device.preset = Some(wanted.trim().to_string());
                        }
                        return Ok(ok(path.display().to_string()));
                    }
                    Some("delete") => crate::presets::delete(&name, kind, &preset_name()?)?,
                    Some(other) => return Err(format!("unknown preset action {other}: expected list|load|save|delete")),
                }
                ok("")
            }
            "modulators" => {
                let (t, d) = self.device(args, 1)?;
                let track = &self.project.tracks[t];
                let mut out = String::new();
                for (i, m) in d.modulators.iter().enumerate() {
                    let mapping = if self.session.mapping == Some((d.id, i)) { " mapping" } else { "" };
                    let _ = writeln!(out, "mod {i} source={} length={} ({}){mapping}", m.source.key(), m.length, crate::model::mod_length_label(m.length, self.project.beats_per_bar));
                    if m.source == crate::model::ModSource::Audio {
                        let settings: Vec<String> = m.follow.params.iter().map(|p| format!("{}={}", p.name, p.format(p.value))).collect();
                        let _ = writeln!(out, "  hears {}, {}, at {:.3}", d.followed(m).map_or("its own track".into(), |s| self.source_text(s)), settings.join(", "), m.follow.now.get());
                    }
                    for (j, p) in m.points.iter().enumerate() {
                        let _ = writeln!(out, "{}", point_line(j, p));
                    }
                    for target in &m.targets {
                        let _ = writeln!(out, "  -> {} amount={:.3}", track.param_label(target.target), target.amount);
                    }
                }
                ok(out.trim_end().to_string())
            }
            "cycle" => {
                let (t, d) = self.device(args, 1)?;
                let device = d.id;
                let beats_per_bar = self.project.beats_per_bar;
                let Some(cycle) = self.project.tracks[t].devices.iter_mut().find(|x| x.id == device).and_then(|d| d.cycle.as_mut()) else {
                    return Err("the device has no cycle (only Time does)".into());
                };
                match args.get(2).map(String::as_str) {
                    None => {
                        let mut out = format!("length={}", crate::model::mod_length_label(cycle.length, beats_per_bar));
                        for p in &cycle.points {
                            let _ = write!(out, "\n{} {} {}", p.beat, p.value, p.shape.key());
                        }
                        return Ok(ok(out));
                    }
                    Some("length") => {
                        let text = args.get(3).ok_or("missing length")?;
                        cycle.set_length(crate::model::parse_mod_length(text, beats_per_bar).ok_or_else(|| format!("invalid length {text}"))?);
                        self.session.action_label = Some("Time Length".into());
                    }
                    Some("point") if args.get(3).map(String::as_str) == Some("add") => {
                        let point = crate::model::AutomationPoint::new(arg::<f64>(args, 4, "beat")?.clamp(0.0, cycle.length), arg::<f32>(args, 5, "value 0..1")?.clamp(0.0, 1.0));
                        let at = crate::model::insert_point(&mut cycle.points, point);
                        self.session.action_label = Some("Edit Time".into());
                        return Ok(ok(at.to_string()));
                    }
                    Some("point") if args.get(3).map(String::as_str) == Some("remove") => {
                        let j: usize = arg(args, 4, "index")?;
                        if j >= cycle.points.len() {
                            return Err(format!("no point {j}"));
                        }
                        cycle.points.remove(j);
                        self.session.action_label = Some("Edit Time".into());
                    }
                    _ => return Err("expected length <len> | preset <name> | point add <beat> <value> | point remove <i>".into()),
                }
                ok("")
            }
            "modulator" => {
                let (t, d) = self.device(args, 1)?;
                let device = d.id;
                let beats_per_bar = self.project.beats_per_bar;
                let index = |args: &[String]| -> Result<usize, String> {
                    let i: usize = arg(args, 2, "modulator index")?;
                    if i < d.modulators.len() { Ok(i) } else { Err(format!("no modulator {i}")) }
                };
                if args.get(2).map(String::as_str) == Some("add") {
                    let length = match args.get(3) {
                        Some(text) => crate::model::parse_mod_length(text, beats_per_bar).ok_or_else(|| format!("invalid length {text}"))?,
                        None => beats_per_bar as f64,
                    };
                    let added = self.project.tracks[t].devices.iter_mut().find(|x| x.id == device).unwrap().add_modulator(crate::model::Modulator::new(length));
                    self.session.action_label = Some("Add Modulator".into());
                    return Ok(ok(added.to_string()));
                }
                let i = index(args)?;
                let at = self.project.tracks[t].devices.iter().position(|x| x.id == device).unwrap();
                if args.get(3).map(String::as_str) == Some("source") {
                    let source = args.get(4).and_then(|k| crate::model::ModSource::from_key(k)).ok_or("expected cycle|audio|pressure|timbre|pitch")?;
                    self.project.tracks[t].devices[at].modulators[i].source = source;
                    self.session.action_label = Some("Modulator Source".into());
                    return Ok(ok(""));
                }
                if args.get(3).map(String::as_str) == Some("sound") {
                    let from = self.source_or_none(args, 4)?;
                    self.project.tracks[t].devices[at].modulators[i].follow.from = from;
                    self.session.action_label = Some("Followed Sound".into());
                    return Ok(ok(""));
                }
                let target = match args.get(3).map(String::as_str) {
                    Some("map" | "unmap") => Some(self.target(args, 4)?),
                    _ => None,
                };
                if let Some((target, _)) = target.filter(|(target, _)| args[3] == "map" && !self.project.tracks[t].automatable(*target)) {
                    return Err(fixed(target));
                }
                let modulators = &mut self.project.tracks[t].devices.iter_mut().find(|x| x.id == device).unwrap().modulators;
                match args.get(3).map(String::as_str) {
                    Some("remove") => {
                        modulators.remove(i);
                        self.session.mapping = None;
                        self.session.action_label = Some("Remove Modulator".into());
                        ok("")
                    }
                    Some("length") => {
                        let text = args.get(4).ok_or("missing length")?;
                        let length = crate::model::parse_mod_length(text, beats_per_bar).ok_or_else(|| format!("invalid length {text}"))?;
                        modulators[i].set_length(length);
                        self.session.action_label = Some("Modulator Length".into());
                        ok("")
                    }
                    Some("band") => {
                        let names = crate::model::follow::BANDS.map(|b| b.0);
                        let band = args.get(4).and_then(|k| names.iter().position(|n| n.eq_ignore_ascii_case(k))).ok_or("expected all|low|mid|high")?;
                        modulators[i].follow.set_band(band);
                        self.session.action_label = Some("Modulator Band".into());
                        ok("")
                    }
                    Some("set") => {
                        let name = args.get(4).ok_or("missing setting")?;
                        let value: f32 = arg(args, 5, "value")?;
                        let param = modulators[i].follow.params.iter_mut().find(|p| p.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("an Audio modulator has no {name}"))?;
                        param.value = param.normalize(value);
                        self.session.action_label = Some(format!("Modulator {}", param.name));
                        ok("")
                    }
                    Some("map") => {
                        let (target, used) = target.unwrap();
                        let amount = match args.get(4 + used) {
                            Some(_) => arg::<f32>(args, 4 + used, "amount")?,
                            None => crate::model::MAP_AMOUNT,
                        };
                        modulators[i].set_amount(target, amount);
                        self.session.action_label = Some("Map Modulator".into());
                        ok("")
                    }
                    Some("unmap") => {
                        modulators[i].unmap(target.unwrap().0);
                        self.session.action_label = Some("Unmap Modulator".into());
                        ok("")
                    }
                    Some("mapping") => {
                        self.session.mapping = (args.get(4).map(String::as_str) != Some("off")).then_some((device, i));
                        self.session.modulator = Some((device, i));
                        ok("")
                    }
                    Some("point") => {
                        let m = &mut modulators[i];
                        let reply = match args.get(4).map(String::as_str) {
                            Some("add") => {
                                let point = crate::model::AutomationPoint::new(arg::<f64>(args, 5, "beat")?.clamp(0.0, m.length), arg::<f32>(args, 6, "value")?.clamp(0.0, 1.0));
                                crate::model::insert_point(&mut m.points, point).to_string()
                            }
                            Some("remove") => {
                                let j: usize = arg(args, 5, "index")?;
                                if j >= m.points.len() {
                                    return Err(format!("no point {j}"));
                                }
                                m.points.remove(j);
                                String::new()
                            }
                            Some("set") => {
                                let j: usize = arg(args, 5, "index")?;
                                let mut point = *m.points.get(j).ok_or_else(|| format!("no point {j}"))?;
                                edit_point(&mut point, &args[6..])?;
                                point.beat = point.beat.min(m.length);
                                m.points[j] = point;
                                crate::model::sort_points(&mut m.points);
                                String::new()
                            }
                            _ => return Err("expected point add|set|remove".into()),
                        };
                        self.session.action_label = Some("Edit Modulator".into());
                        ok(reply)
                    }
                    _ => return Err("expected add|remove|source|sound|band|set|length|map|unmap|mapping|point".into()),
                }
            }
            "paint" => {
                let id = Uid(arg(args, 1, "clip id")?);
                let Some(ClipContent::Animation(drawing)) = self.project.clip_mut(id).map(|c| &mut c.content) else { return Err(format!("no animation clip {}", id.0)) };
                match args.get(2).map(String::as_str) {
                    None => {
                        let lines: Vec<String> = drawing.frames.iter().enumerate().map(|(i, f)| format!("frame {i} beat={} strokes={}", f.beat, f.strokes.len())).collect();
                        ok(lines.join("\n"))
                    }
                    Some("stroke") => {
                        let beat: f64 = arg(args, 3, "beat")?;
                        let color = args.get(4).ok_or("missing colour")?;
                        let hex = color.strip_prefix('#').filter(|h| h.len() == 8).and_then(|h| u32::from_str_radix(h, 16).ok()).ok_or("expected a colour as #rrggbbaa")?;
                        let size: f32 = arg(args, 5, "size")?;
                        let mut stroke = crate::model::Stroke::plain(hex.to_be_bytes(), size, Vec::new());
                        for word in &args[6..] {
                            if word == "erase" {
                                stroke.erase = true;
                            } else if let Some(taper) = word.strip_prefix("taper=") {
                                stroke.taper = taper.parse::<f32>().map_err(|_| format!("bad taper {taper}"))?.clamp(0.0, 1.0);
                            } else {
                                let point = word.split_once(',').and_then(|(x, y)| Some([x.parse().ok()?, y.parse().ok()?])).ok_or_else(|| format!("bad point {word}"))?;
                                stroke.points.push(point);
                            }
                        }
                        if stroke.points.is_empty() {
                            return Err("a stroke needs a point".into());
                        }
                        drawing.add_stroke(beat.max(0.0), stroke);
                        self.session.action_label = Some("Paint Stroke".into());
                        ok("")
                    }
                    Some("delete") => {
                        drawing.remove_frame(arg(args, 3, "beat")?);
                        self.session.action_label = Some("Delete Frame".into());
                        ok("")
                    }
                    Some("tween") => {
                        let on = args.get(4).map(String::as_str) != Some("off");
                        drawing.set_tween(arg(args, 3, "beat")?, on);
                        self.session.action_label = Some(if on { "Tween Frame" } else { "Hold Frame" }.into());
                        ok("")
                    }
                    _ => return Err("expected stroke|delete|tween".into()),
                }
            }
            "brush" => {
                let brush = &mut self.session.brush;
                match args.get(1).map(String::as_str) {
                    Some("color") => {
                        let color = args.get(2).ok_or("missing colour")?;
                        let hex = color.strip_prefix('#').filter(|h| h.len() == 8).and_then(|h| u32::from_str_radix(h, 16).ok()).ok_or("expected a colour as #rrggbbaa")?;
                        brush.color = hex.to_be_bytes();
                    }
                    Some("size") => brush.size = arg::<f32>(args, 2, "size")?.clamp(0.5, 300.0),
                    Some("smoothing") => brush.smoothing = arg::<f32>(args, 2, "smoothing")?.clamp(0.0, 1.0),
                    Some("taper") => brush.taper = arg::<f32>(args, 2, "taper")?.clamp(0.0, 1.0),
                    Some("song-opacity") => brush.song_opacity = arg::<f32>(args, 2, "opacity")?.clamp(0.0, 1.0),
                    Some("tool") => {
                        let name = args.get(2).map(String::as_str).unwrap_or_default();
                        brush.tool = crate::session::PaintTool::ALL.into_iter().find(|t| t.key() == name).ok_or("expected brush|eraser|line")?;
                    }
                    Some("backdrop") => {
                        brush.backdrop = match args.get(2).map(String::as_str) {
                            Some("paper") => crate::session::Backdrop::Paper,
                            Some("song") => crate::session::Backdrop::Song,
                            _ => return Err("expected paper|song".into()),
                        }
                    }
                    None => {}
                    _ => return Err("expected tool|color|size|smoothing|taper|backdrop|song-opacity".into()),
                }
                let [r, g, b, a] = brush.color;
                ok(format!(
                    "tool={} color=#{r:02x}{g:02x}{b:02x}{a:02x} size={} smoothing={} taper={} backdrop={} song-opacity={}",
                    brush.tool.key(),
                    brush.size,
                    brush.smoothing,
                    brush.taper,
                    if brush.backdrop == crate::session::Backdrop::Song { "song" } else { "paper" },
                    brush.song_opacity
                ))
            }
            "key-pick" => {
                let (_, d) = self.device(args, 1)?;
                if d.name != "Chroma Key" {
                    return Err(format!("device {} is no Chroma Key", d.id.0));
                }
                self.session.key_pick = (args.get(2).map(String::as_str) != Some("off")).then_some(d.id);
                ok("")
            }
            "handles" => {
                let (_, d) = self.device(args, 1)?;
                if !d.is_placed() {
                    return Err(format!("device {} is no Mask or Transform", d.id.0));
                }
                let on = args.get(2).map(String::as_str) != Some("off");
                self.session.placing = on.then_some(d.id).or(self.session.placing.filter(|id| *id != d.id));
                ok("")
            }
            "path" => {
                use crate::model::{ParamTarget, mask};
                let (t, d) = self.device(args, 1)?;
                if !d.is_mask() {
                    return Err(format!("device {} is no Mask", d.id.0));
                }
                let id = d.id;
                let beat = self.session.transport.playhead;
                let track = &mut self.project.tracks[t];
                let count = track.mask_points(id);
                let numbered = |i: usize| match arg::<usize>(args, i, "point")? {
                    k if (1..=count).contains(&k) => Ok(k - 1),
                    k => Err(format!("no point {k}: the path has {count}")),
                };
                match args.get(2).map(String::as_str) {
                    None | Some("list") => {
                        let mut out = String::new();
                        for k in 0..count {
                            let at = |field: usize| track.device_value(id, mask::point(k, field), beat);
                            let _ = writeln!(out, "{} x={:.1} y={:.1} curve={:.0}", k + 1, at(mask::POINT_X), at(mask::POINT_Y), at(mask::POINT_CURVE));
                        }
                        ok(out.trim_end())
                    }
                    Some("add") => {
                        let k = numbered(3)? + 1;
                        let curve = if args.len() > 6 { arg::<f32>(args, 6, "curve")? } else { 0.0 };
                        let new = mask::Point { x: arg::<f32>(args, 4, "x")? / 100.0, y: arg::<f32>(args, 5, "y")? / 100.0, curve: curve / 100.0 };
                        if !track.add_mask_point(id, k, new) {
                            return Err(format!("a path has {} points at most", mask::MOST));
                        }
                        self.session.action_label = Some("Add Mask Point".into());
                        ok((k + 1).to_string())
                    }
                    Some("move") => {
                        let k = numbered(3)?;
                        let mut set = vec![(mask::POINT_X, arg::<f32>(args, 4, "x")?), (mask::POINT_Y, arg::<f32>(args, 5, "y")?)];
                        if args.len() > 6 {
                            set.push((mask::POINT_CURVE, arg::<f32>(args, 6, "curve")?));
                        }
                        for (field, value) in set {
                            track.place(ParamTarget::Device { device: id, param: mask::point(k, field) }, value, beat);
                        }
                        self.session.action_label = Some("Move Mask Point".into());
                        ok("")
                    }
                    Some("remove") => {
                        if !track.remove_mask_point(id, numbered(3)?) {
                            return Err(format!("a path keeps {} points", mask::LEAST));
                        }
                        self.session.action_label = Some("Remove Mask Point".into());
                        ok("")
                    }
                    Some(other) => return Err(format!("path: {other}?")),
                }
            }
            "param-value" => {
                let t = self.track_index(args, 1)?;
                let (target, used) = self.target(args, 2)?;
                let beat = match args.get(2 + used) {
                    Some(_) => arg::<f64>(args, 2 + used, "beat")?,
                    None => self.session.transport.playhead,
                };
                let track = &self.project.tracks[t];
                let param = track.param(target).ok_or("no such parameter")?;
                let value = track.live_value(target, beat).unwrap_or(param.value);
                ok(format!("{value:.4} {}", param.format(value)))
            }
            "set-param" => {
                let (t, d) = self.device(args, 1)?;
                let id = d.id;
                let index: usize = arg(args, 2, "param index")?;
                let value: f32 = arg(args, 3, "value")?;
                let device = self.project.tracks[t].devices.iter_mut().find(|d| d.id == id).unwrap();
                let param = device.params.get_mut(index).ok_or_else(|| format!("no param {index}"))?;
                param.value = value.clamp(0.0, 1.0);
                ok(param.format(param.value))
            }
            "move" => {
                let p = egui::pos2(arg(args, 1, "x")?, arg(args, 2, "y")?);
                Reply::Input(vec![(egui::Modifiers::NONE, vec![egui::Event::PointerMoved(p)])])
            }
            "click" => {
                let p = egui::pos2(arg(args, 1, "x")?, arg(args, 2, "y")?);
                let rest = &args[3..];
                let m = modifiers(rest);
                let button = if rest.iter().any(|a| a == "right") { egui::PointerButton::Secondary } else { egui::PointerButton::Primary };
                let times = if rest.iter().any(|a| a == "double") { 2 } else { 1 };
                let mut batches = vec![(m, vec![egui::Event::PointerMoved(p)])];
                for _ in 0..times {
                    batches.push((m, vec![pointer(p, button, true, m)]));
                    batches.push((m, vec![pointer(p, button, false, m)]));
                }
                batches.push((m, Vec::new()));
                Reply::Input(batches)
            }
            "drag" => {
                let a = egui::pos2(arg(args, 1, "x1")?, arg(args, 2, "y1")?);
                let b = egui::pos2(arg(args, 3, "x2")?, arg(args, 4, "y2")?);
                let steps: usize = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(12).max(1);
                let m = modifiers(&args[5..]);
                let button = if args[5..].iter().any(|a| a == "middle") {
                    egui::PointerButton::Middle
                } else if args[5..].iter().any(|a| a == "right") {
                    egui::PointerButton::Secondary
                } else {
                    egui::PointerButton::Primary
                };
                let mut batches = vec![
                    (m, vec![egui::Event::PointerMoved(a)]),
                    (m, vec![pointer(a, button, true, m)]),
                ];
                for i in 1..=steps {
                    batches.push((m, vec![egui::Event::PointerMoved(a.lerp(b, i as f32 / steps as f32))]));
                }
                batches.push((m, vec![pointer(b, button, false, m)]));
                batches.push((m, Vec::new()));
                Reply::Input(batches)
            }
            "scroll" => {
                let p = egui::pos2(arg(args, 1, "x")?, arg(args, 2, "y")?);
                let delta = egui::vec2(arg(args, 3, "dx")?, arg(args, 4, "dy")?);
                let m = modifiers(&args[5..]);
                let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, modifiers: m };
                Reply::Input(vec![(m, vec![egui::Event::PointerMoved(p)]), (m, vec![wheel]), (m, Vec::new()), (m, Vec::new()), (m, Vec::new())])
            }
            "type" => {
                let text = args[1..].join(" ");
                Reply::Input(vec![(egui::Modifiers::NONE, vec![egui::Event::Text(text)]), (egui::Modifiers::NONE, Vec::new())])
            }
            "key" => {
                let name = args.get(1).ok_or("missing key")?;
                let key = egui::Key::from_name(name).ok_or_else(|| format!("unknown key {name}"))?;
                let m = modifiers(&args[2..]);
                let event = |pressed| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: m,
                };
                // As egui-winit sends them on macOS: Cmd+C and Cmd+X as copy and cut, and Cmd+V's
                // press dropped, as it is when the system clipboard holds no text.
                let first = match key {
                    egui::Key::C if m.command => vec![egui::Event::Copy],
                    egui::Key::X if m.command => vec![egui::Event::Cut],
                    egui::Key::V if m.command => Vec::new(),
                    _ => vec![event(true)],
                };
                Reply::Input(vec![(m, first), (m, vec![event(false)]), (m, Vec::new())])
            }
            "undo" => {
                self.history.undo(&mut self.project, &mut self.session.selection);
                self.session.selection.prune(&self.project);
                ok("")
            }
            "redo" => {
                self.history.redo(&mut self.project, &mut self.session.selection);
                self.session.selection.prune(&self.project);
                ok("")
            }
            "new" => {
                self.new_tab();
                match self.file_error.take() {
                    Some(e) => return Err(e),
                    None => ok(""),
                }
            }
            "session" => match args.get(1).map(String::as_str) {
                None => ok(self.session_text(true)),
                Some("host") => {
                    let password = args.get(2).ok_or("missing password")?;
                    let code = self.host_session(password, cfg!(feature = "report"))?;
                    self.session.multiplayer.password = password.clone();
                    ok(code)
                }
                Some("join") => {
                    self.join_session(args.get(2).ok_or("missing code")?, args.get(3).ok_or("missing password")?)?;
                    ok("")
                }
                Some("leave") => ok(self.leave_session()?),
                Some(what @ ("kick" | "find")) => {
                    let who = args.get(2).ok_or("missing person")?;
                    let people = self.multiplayer.as_ref().map_or(&[][..], |m| &m.people);
                    let seat = people.iter().find(|p| p.name.eq_ignore_ascii_case(who) || p.seat.to_string() == *who).ok_or_else(|| format!("no {who} here"))?.seat;
                    if what == "kick" { self.remove_person(seat)? } else { self.find_person(seat)? }
                    ok("")
                }
                _ => return Err("expected host|join|leave|kick|find".into()),
            },
            "show-multiplayer" => {
                self.session.multiplayer.open = args.get(1).map(String::as_str) != Some("off");
                ok("")
            }
            "missing-plugins" => ok(self
                .session
                .multiplayer
                .missing
                .iter()
                .map(|m| {
                    let devices = m.devices.iter().map(|d| d.0.to_string()).collect::<Vec<_>>().join(",");
                    format!("{} {} devices={devices} tracks={:?} replaced-with={}", m.key, m.name, m.tracks, m.stand_in.as_deref().unwrap_or("nothing"))
                })
                .collect::<Vec<_>>()
                .join("\n")),
            "replace-plugin" => {
                let device = Uid(arg(args, 1, "device id")?);
                let name = args.get(2).ok_or("missing name, or none")?;
                let kind = self.project.tracks.iter().chain(std::iter::once(&self.project.master)).flat_map(|t| &t.devices).find(|d| d.id == device && d.plugin.is_some()).ok_or("no such plugin")?.kind;
                let with = match name.as_str() {
                    "none" => None,
                    name => Some(
                        Device::catalog(kind)
                            .iter()
                            .find(|n| n.eq_ignore_ascii_case(name))
                            .map(|n| Replacement::BuiltIn(n.to_string()))
                            .or_else(|| self.session.plugin_list.iter().find(|p| p.kind() == kind && p.name.eq_ignore_ascii_case(name)).cloned().map(Replacement::Plugin))
                            .ok_or_else(|| format!("no {name} to put in its place"))?,
                    ),
                };
                self.replace_plugins(&[device], with.as_ref())?;
                ok("")
            }
            "keep-replacement" => {
                self.keep_replacements(&[Uid(arg(args, 1, "device id")?)]);
                ok("")
            }
            "projects" => ok(self
                .project_tabs()
                .iter()
                .enumerate()
                .map(|(i, t)| format!("{}{} {}{}", if i == self.front { ">" } else { " " }, i + 1, t.name, if t.dirty { " •" } else { "" }))
                .collect::<Vec<_>>()
                .join("\n")),
            "project" => {
                let n: usize = arg(args, 1, "tab number")?;
                self.show_project(n.wrapping_sub(1))?;
                ok("")
            }
            "close-project" => {
                if self.dirty() && args.get(1).map(String::as_str) != Some("discard") {
                    return Err("unsaved changes (close-project discard closes it anyway)".into());
                }
                self.close_front();
                ok("")
            }
            "history" if args.len() > 1 => {
                let n: usize = arg(args, 1, "entry")?;
                let entry = self.history.entries().get(n.wrapping_sub(1)).ok_or("no such entry")?;
                let mut out = format!("{} ({} ops)\n", entry.label, entry.ops.len());
                for op in &entry.ops {
                    let _ = writeln!(out, "{op}");
                }
                ok(out.trim_end().to_string())
            }
            "history" => {
                let mut out = String::new();
                let (entries, theirs) = (self.history.entries(), self.history.theirs());
                let others = if theirs.is_empty() { String::new() } else { format!(" others={}", theirs.len()) };
                let _ = writeln!(out, "{} entries cursor={}{others}", entries.len(), self.history.cursor());
                for row in self.history.rows() {
                    match row {
                        crate::history::Row::Mine(0) => {}
                        crate::history::Row::Mine(p) => {
                            let e = &entries[p - 1];
                            let mark = if p == self.history.cursor() { ">" } else { " " };
                            let _ = writeln!(out, "{mark}{p} {} ({} ops) parent={}", e.label, e.ops.len(), e.parent);
                        }
                        crate::history::Row::Theirs(k) => {
                            let t = &theirs[k];
                            let _ = writeln!(out, " - {} ({} ops) by {}", t.label, t.ops.len(), t.by);
                        }
                    }
                }
                ok(out.trim_end().to_string())
            }
            "history-jump" => {
                let target: usize = arg(args, 1, "history index")?;
                self.history.jump(target, &mut self.project, &mut self.session.selection)?;
                ok("")
            }
            "history-verify" => {
                let (replayed, selection) = self.history.replay(self.history.cursor())?;
                let mut current = self.project.clone();
                for d in current.tracks.iter_mut().chain(std::iter::once(&mut current.master)).flat_map(|t| &mut t.devices) {
                    if let Some(p) = &mut d.plugin {
                        p.state = None;
                    }
                }
                if replayed != current {
                    return Err("replayed project differs from current project".into());
                }
                if selection != self.session.selection {
                    return Err("replayed selection differs from current selection".into());
                }
                ok(format!("replayed {} entries from an empty document", self.history.cursor()))
            }
            "open" => {
                let path = PathBuf::from(args.get(1).ok_or("missing path")?);
                self.open_path(&path);
                match self.file_error.take() {
                    Some(e) => return Err(e),
                    None => ok(""),
                }
            }
            "save" => {
                let path = match args.get(1) {
                    Some(p) => PathBuf::from(p),
                    None => self.path.clone().ok_or("project has no path yet")?,
                };
                if !self.save_to(path) {
                    return Err(self.file_error.take().unwrap_or_default());
                }
                ok(self.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default())
            }
            "screenshot" => {
                let path = PathBuf::from(args.get(1).ok_or("missing path")?);
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
                ctx.request_repaint();
                Reply::Screenshot(path)
            }
            "scope" => {
                use crate::ui::scope::{LENGTHS, Show, ZOOMS};
                let panel = &mut self.session.scope_panel;
                let mut words = args[1..].iter().map(String::as_str);
                while let Some(key) = words.next() {
                    let value = words.next().ok_or_else(|| format!("missing a value for {key}"))?;
                    match key {
                        "length" => panel.length = LENGTHS.iter().position(|(n, _)| n.replace(' ', "").eq_ignore_ascii_case(&value.replace(' ', ""))).ok_or("expected 1/16|1/8|1/4|1/2|1bar|2bars|4bars")?,
                        "show" => panel.show = Show::ALL.into_iter().find(|s| s.label().eq_ignore_ascii_case(value)).ok_or("expected sum|layers|both")?,
                        "zoom" => panel.zoom = ZOOMS.iter().position(|z| value.trim_end_matches('x').parse::<f32>().is_ok_and(|v| v == *z)).ok_or("expected 1|2|4|8")?,
                        _ => return Err(format!("expected length|show|zoom, not {key}")),
                    }
                }
                let traces = &panel.traces;
                let heard = |id: crate::model::Uid| traces.lines.get(&id).map_or(0.0, |l| l.iter().fold(0f32, |m, v| m.max(v[1] - v[0])));
                let mut out = format!("length={} show={} zoom={} window={} shown={}\n", LENGTHS[panel.length].0, panel.show.label(), ZOOMS[panel.zoom], traces.window, panel.shown);
                for (id, track, _) in crate::ui::scope::devices(&self.project) {
                    out += &format!("device {} \"{track}\" hidden={} range={:.3}\n", id.0, panel.hidden.contains(&id), heard(id));
                }
                out += &format!("sum range={:.3}", heard(crate::audio::scope::SUM));
                ok(out)
            }
            "meters" => {
                use crate::ui::meters::Section;
                let mut i = 1;
                while let Some(key) = args.get(i).map(String::as_str) {
                    match key {
                        "source" => {
                            self.session.meters_panel.source = match args.get(i + 1).map(String::as_str) {
                                Some("master") => None,
                                _ => Some(self.project.tracks[self.track_index(args, i + 1)?].id),
                            };
                            i += 2;
                        }
                        "section" => {
                            let section = args.get(i + 1).and_then(|s| Section::from_key(s)).ok_or("expected a section: levels|loudness|spectrum|waveform|stereo")?;
                            match args.get(i + 2).map(String::as_str) {
                                Some("on") => section.set_shown(true),
                                Some("off") => section.set_shown(false),
                                _ => return Err("expected on|off".into()),
                            }
                            i += 3;
                        }
                        _ => return Err(format!("expected source|section, not {key}")),
                    }
                }
                let panel = &self.session.meters_panel;
                if !panel.measuring_now {
                    return Err("the Meters panel isn't showing: place it first (layout place meters top)".into());
                }
                let sections: Vec<&str> = Section::shown().into_iter().map(Section::key).collect();
                ok(format!("{} sections={}", panel.describe(&self.project), sections.join(",")))
            }
            "meters-reset" => {
                self.session.meters_panel.reset();
                ok("")
            }
            "window-size" => {
                let size = egui::vec2(arg(args, 1, "width")?, arg(args, 2, "height")?);
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                ok("")
            }
            "quit" => {
                self.allow_close = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
                ok("")
            }
            other => return Err(format!("unknown command {other} (try help)")),
        })
    }
}

fn describe_meter(m: &crate::model::Section) -> String {
    format!(
        "start={} {}/4 swing={:.0}% {} scale={}",
        m.start,
        m.beats_per_bar,
        m.swing * 100.0,
        crate::model::division::label(m.swing_unit, &crate::ui::sections::swing_units()),
        m.scale.map_or("none".into(), |s| format!("{}:{}", crate::model::NOTE_NAMES[s.root as usize], s.kind.key()))
    )
}

fn set_meter(meter: &mut crate::model::Section, key: &str, values: &[String]) -> Result<(), String> {
    let text = values.join(" ");
    match key {
        "scale" => {
            meter.scale = match text.as_str() {
                "" | "none" | "off" => None,
                _ => Some(crate::model::Scale::parse(&text).ok_or("expected <root> <scale>, e.g. A minor, or none")?),
            }
        }
        "swing" => {
            let mut words = text.split_whitespace();
            meter.swing = (words.next().unwrap_or("").trim_end_matches('%').parse::<f64>().map_err(|_| "expected swing percent [unit]")? / 100.0).clamp(0.0, 1.0);
            if let Some(unit) = words.next() {
                meter.swing_unit = crate::model::division::parse(unit, &crate::ui::sections::swing_units()).ok_or("expected a unit: 1/4, 1/8, 1/16 or 1/32")?;
            }
        }
        "time-signature" => meter.beats_per_bar = text.trim_end_matches("/4").parse::<u32>().map_err(|_| "expected beats per bar")?.clamp(1, 16),
        _ => return Err("expected scale|swing|time-signature".into()),
    }
    Ok(())
}
