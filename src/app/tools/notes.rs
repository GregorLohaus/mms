//! The notes of MIDI clips and the layers of effects over them.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::json;

use super::{App, CLIP, Did, ON, Run, changes, done, something};
use crate::mcp::tool::{Args, Kind, Param, Tool};
use crate::model::note_ops::{self, Direction, LayerKind, LayerSettings, NoteLayer, Pattern};
use crate::model::{AutomationPoint, AutomationShape, ExpressionKind, MidiData, Note, Uid};
use crate::session::NoteLane;

const NOTE: Param = Param::new("note", Kind::Id, "A note's id in its clip (get_clips notes)").needed();
const PITCH: Param = Param::new("pitch", Kind::count(0, 127), "A MIDI note: 60 is C3");
const AT_START: Param = Param::new("start", Kind::any("beats of the content"), "Where it starts");
const LASTS: Param = Param::new("length", Kind::Number { least: 0.001, most: f64::INFINITY, unit: "beats" }, "How long it lasts");
const VELOCITY: Param = Param::new("velocity", Kind::within(0.0, 1.0), "How hard it is struck; a new one 0.8 without it");
const PAN: Param = Param::new("pan", Kind::within(-1.0, 1.0), "From left (-1) to right (1)");
const NEW_NOTES: Param = Param::new("notes", Kind::List(&Kind::Fields(&[PITCH.needed(), AT_START.needed(), LASTS.needed(), VELOCITY, PAN])), "The notes to write").needed();
const NOTE_CHANGES: Param = Param::new("changes", Kind::List(&Kind::Fields(&[NOTE, PITCH, AT_START, LASTS, VELOCITY, PAN])), "Each note with what is to be different of it").needed();
const NOTE_IDS: Param = Param::new("note_ids", Kind::List(&Kind::Id), "Which notes, by their ids; where it may be left out, the selected ones, or else all").needed();
const SOME: Param = Param { needed: false, ..NOTE_IDS };
const AT: Param = Param::new("at", Kind::any("beats of the content"), "Where in the clip").needed();
const WHAT: Param = Param::new("expression", Kind::Choice(|| ExpressionKind::ALL.into_iter().map(|k| k.key()).collect()), "Slide is the pitch, in semitones from the note's own; pressure and timbre go from 0 to 1").needed();
const CURVE: Param = Param::new(
    "curve",
    Kind::List(&Kind::Fields(&[
        Param::new("at", Kind::within(0.0, 1.0), "How far through the note, from 0 to 1").needed(),
        Param::new("value", Kind::any(""), "What it is there").needed(),
        Param::new("shape", Kind::Choice(|| AutomationShape::ALL.into_iter().map(|s| s.key()).collect()), "How it goes on to the next point"),
    ])),
    "The points it goes through; without it, none",
);
const GRID: Param = Param::new("grid", Kind::Number { least: 0.015625, most: 64.0, unit: "beats" }, "How far apart its steps are: 0.25 is a sixteenth");
const FACTOR: Param = Param::new("factor", Kind::within(0.01, 100.0), "How many times as long: 2 is twice, 0.5 half").needed();
const LANE: Param = Param::new("lane", Kind::Choice(|| NoteLane::ALL.into_iter().map(|l| l.key()).collect()), "What the bars under the notes are").needed();

pub static NOTES: Tool<Run> = Tool {
    name: "notes",
    title: "Notes",
    about: "Writes, changes and deletes the notes of a MIDI clip, and says how the piano roll shows them. get_clips notes tells them.",
    open: false,
    actions: &[
        changes("add", "writes notes; gives their ids", &[CLIP, NEW_NOTES], |app, _, args| {
            let new: Vec<Given> = args.need("notes")?;
            let midi = app.midi_mut(args)?;
            let ids: Vec<u32> = new
                .into_iter()
                .map(|given| {
                    let mut note = Note::new(0, 0.0, 0.0, 0.8);
                    given.put(&mut note);
                    midi.add(note)
                })
                .collect();
            Ok(json!({ "note_ids": ids }).into())
        }),
        changes("set", "changes what is given of notes", &[CLIP, NOTE_CHANGES], |app, _, args| {
            let changes: Vec<Given> = args.need("changes")?;
            let midi = app.midi_mut(args)?;
            all_there(midi, changes.iter().filter_map(|c| c.note))?;
            for given in changes {
                if let Some(note) = midi.notes.iter_mut().find(|n| Some(n.id) == given.note) {
                    given.put(note);
                }
            }
            done()
        }),
        changes("remove", "deletes notes", &[CLIP, NOTE_IDS], |app, _, args| {
            let ids: BTreeSet<u32> = args.need("note_ids")?;
            let midi = app.midi_mut(args)?;
            all_there(midi, ids.iter().copied())?;
            midi.notes.retain(|n| !ids.contains(&n.id));
            app.session.selection.prune(&app.project);
            done()
        }),
        changes("stretch", "makes notes and the gaps between them longer or shorter together, from where the first starts", &[CLIP, FACTOR, SOME], |app, _, args| {
            let factor = args.need("factor")?;
            on_notes(app, args, "Stretch Notes", |midi, ids| note_ops::stretch(&mut midi.notes, ids, factor))
        }),
        changes("cut", "cuts a note in two; gives the second one's id", &[CLIP, NOTE, AT], |app, _, args| {
            let note: u32 = args.need("note")?;
            let midi = app.midi_mut(args)?;
            let index = midi.notes.iter().position(|n| n.id == note).ok_or_else(|| no_note(note))?;
            let made = crate::model::cut_note(&mut midi.notes, index, args.need("at")?).ok_or("that isn't inside the note")?;
            app.step("Cut Note");
            Ok(json!({ "note": made }).into())
        }),
        changes("express", "draws how a note's pitch, pressure or timbre changes while it sounds", &[CLIP, NOTE, WHAT, CURVE], |app, _, args| {
            let (id, kind): (u32, _) = (args.need("note")?, expression(args)?);
            let points: Vec<Bend> = args.get("curve").unwrap_or_default();
            let mut curve = points.iter().map(|p| p.point(kind)).collect::<Result<Vec<_>, _>>()?;
            crate::model::sort_points(&mut curve);
            let note = app.midi_mut(args)?.notes.iter_mut().find(|n| n.id == id).ok_or_else(|| no_note(id))?;
            *note.curve_mut(kind) = curve;
            app.did(format!("Edit {}", kind.label()))
        }),
        changes("show_lane", "picks what the bars under the notes are", &[LANE], |app, _, args| {
            app.session.note_lane = NoteLane::from_key(&args.need::<String>("lane")?).ok_or("no such lane")?;
            done()
        }),
        changes("show_expression", "shows the expression curves over the notes, or hides them", &[ON.needed()], |app, _, args| {
            app.session.show_expression = args.on("on");
            app.session.expression_edit &= app.session.show_expression;
            done()
        }),
        changes("edit_expression", "has the mouse draw one of the expression curves", &[ON.needed(), Param { needed: false, ..WHAT }], |app, _, args| {
            if args.raw("expression").is_some() {
                app.session.expression = expression(args)?;
                app.session.show_expression = true;
            }
            app.session.expression_edit = args.on("on");
            app.session.show_expression |= app.session.expression_edit;
            done()
        }),
        changes("fold", "shows only the rows of the piano roll that are of use: named notes, the scale's, and those there are notes on", &[ON.needed()], |app, _, args| {
            app.session.fold = args.on("on");
            done()
        }),
    ],
};

/// What is given of a note, the one it is about if there is one yet.
#[derive(Deserialize)]
struct Given {
    note: Option<u32>,
    pitch: Option<u8>,
    start: Option<f64>,
    length: Option<f64>,
    velocity: Option<f32>,
    pan: Option<f32>,
}

impl Given {
    fn put(self, note: &mut Note) {
        note.pitch = self.pitch.unwrap_or(note.pitch);
        note.start = self.start.unwrap_or(note.start);
        note.length = self.length.unwrap_or(note.length);
        note.velocity = self.velocity.unwrap_or(note.velocity);
        note.pan = self.pan.unwrap_or(note.pan);
    }
}

/// A point of an expression curve, in the expression's own units.
#[derive(Deserialize)]
struct Bend {
    at: f64,
    value: f32,
    shape: Option<String>,
}

impl Bend {
    fn point(&self, kind: ExpressionKind) -> Result<AutomationPoint, String> {
        let shape = self.shape.as_deref().map_or(Some(AutomationShape::Curve), AutomationShape::from_key).ok_or("no such shape")?;
        Ok(AutomationPoint { shape, ..AutomationPoint::new(self.at, kind.normalize(self.value)) })
    }
}

fn expression(args: &Args) -> Result<ExpressionKind, String> {
    ExpressionKind::from_key(&args.need::<String>("expression")?).ok_or_else(|| "no such expression".into())
}

fn no_note(id: u32) -> String {
    format!("no note {id} (get_clips notes lists them)")
}

fn all_there(midi: &MidiData, ids: impl IntoIterator<Item = u32>) -> Result<(), String> {
    ids.into_iter().find(|id| !midi.notes.iter().any(|n| n.id == *id)).map_or(Ok(()), |gone| Err(no_note(gone)))
}

/// Does something to the notes given, else to the selected ones, else to all; `act` says which are
/// there instead. Gives how many the clip has then.
fn on_notes(app: &mut App, args: &Args, step: &str, act: impl FnOnce(&mut MidiData, &BTreeSet<u32>) -> BTreeSet<u32>) -> Did {
    let selected = &app.session.selection.notes;
    let (given, picked) = (args.get::<BTreeSet<u32>>("note_ids"), !selected.is_empty());
    let ids = given.clone().unwrap_or_else(|| selected.clone());
    let midi = app.midi_mut(args)?;
    all_there(midi, given.iter().flatten().copied())?;
    let now = act(midi, &ids);
    let count = midi.notes.len();
    if given.is_none() && picked {
        app.session.selection.notes = now;
    }
    app.step(step);
    Ok(json!({ "notes": count }).into())
}

const LAYER: Param = Param::new("layer", Kind::INDEX, "A layer's index in the clip (get_clips layers)").needed();
const KIND: Param = Param::new("kind", Kind::Choice(|| LayerKind::ALL.into_iter().map(|k| k.key()).collect()), "What it does to the notes under it").needed();
const START: Param = Param::new("start", Kind::from_zero("beats of the content"), "Where it starts").needed();
const END: Param = Param::new("end", Kind::from_zero("beats of the content"), "Where it ends").needed();
const FROM: Param = Param { needed: false, ..START };
const TO: Param = Param { needed: false, ..END };
const PLACE: Param = Param::new("place", Kind::INDEX, "The index it goes to").needed();

/// What a layer can be set to, after what says which it is.
macro_rules! settings {
    ($($which:expr),*) => {
        &[
            $($which,)*
            GRID,
            Param::new("strength", Kind::within(0.0, 1.0), "quantize: how far notes go to the grid"),
            Param::new("ends", Kind::Flag, "quantize: the ends of notes too"),
            Param::new("pattern", Kind::Choice(|| Pattern::ALL.into_iter().map(|p| p.key()).collect()), "quantize: where the grid's steps are"),
            Param::new("accent", Kind::within(0.0, 1.0), "quantize: how far velocities follow the pattern's accents"),
            Param::new("direction", Kind::Choice(|| Direction::ALL.into_iter().map(|d| d.key()).collect()), "arpeggiate and strum: the order of the notes"),
            Param::new("octaves", Kind::count(1, 4), "arpeggiate: over how many octaves"),
            Param::new("gate", Kind::within(0.05, 1.0), "arpeggiate and slice: how much of a step a note lasts"),
            Param::new("gap", Kind::Number { least: -0.25, most: 0.25, unit: "beats" }, "legato: between a note and the next"),
            Param::new("glide", Kind::within(0.05, 1.0), "slide: how much of a note the slide takes"),
            Param::new("spread", Kind::Number { least: 0.0, most: 0.25, unit: "beats" }, "strum: from one note to the next"),
            Param::new("ramp", Kind::within(-0.5, 0.5), "strum: how much louder the last note is than the first"),
            Param::new("velocity", Kind::within(0.0, 0.5), "humanize: how far velocities stray"),
            Param::new("pan", Kind::within(0.0, 0.5), "humanize: how far notes stray to the sides"),
            Param::new("pressure", Kind::within(0.0, 0.5), "humanize: how far pressure strays"),
            Param::new("timbre", Kind::within(0.0, 0.5), "humanize: how far timbre strays"),
            Param::new("seed", Kind::count(0, u32::MAX as i64), "humanize: another number strays otherwise"),
        ]
    };
}

const SETTINGS: &[Param] = settings![CLIP, LAYER];
const WRITING: &[Param] = settings![CLIP, KIND, SOME];

pub static LAYERS: Tool<Run> = Tool {
    name: "note_layers",
    title: "Layers of note effects",
    about: "Puts effects over a stretch of a MIDI clip's notes that change what plays and leave the notes as they are drawn. get_clips layers tells them.",
    open: false,
    actions: &[
        changes("add", "adds a layer on top of the others; gives its index", &[CLIP, KIND, START, END, GRID], |app, _, args| {
            let kind = LayerKind::from_key(&args.need::<String>("kind")?).ok_or("no such kind")?;
            let (start, end) = stretch(args)?;
            let id = app.project.new_id();
            let layers = &mut app.midi_mut(args)?.layers;
            layers.push(NoteLayer::new(id, kind, start, end, args.get("grid").unwrap_or(0.25)));
            let index = layers.len() - 1;
            app.step(format!("{} Layer", kind.label()));
            Ok(json!({ "layer": index }).into())
        }),
        changes("write", "does to notes at once what a layer would", WRITING, |app, _, args| {
            let kind = LayerKind::from_key(&args.need::<String>("kind")?).ok_or("no such kind")?;
            let grid = args.get("grid").unwrap_or(app.grid());
            let mut settings = LayerSettings::default();
            given(&mut settings, args);
            on_notes(app, args, &format!("{} Notes", kind.label()), |midi, ids| {
                let ids = if ids.is_empty() { midi.notes.iter().map(|n| n.id).collect() } else { ids.clone() };
                note_ops::apply_in(kind, &mut midi.notes, Some(&ids), (0.0, f64::INFINITY), grid, &settings)
            })
        }),
        changes("move", "has a layer cover another stretch", &[CLIP, LAYER, START, END], |app, _, args| {
            let (start, end) = stretch(args)?;
            let layer = layer_mut(app, args)?;
            (layer.start, layer.end) = (start, end);
            app.did("Move Layer")
        }),
        changes("set", "changes what is given of a layer's settings; each says which kinds have it", SETTINGS, set_layer),
        changes("toggle", "turns a layer off, or on again", &[CLIP, LAYER], |app, _, args| {
            let layer = layer_mut(app, args)?;
            layer.enabled = !layer.enabled;
            app.did("Toggle Layer")
        }),
        changes("order", "moves a layer up or down among the others", &[CLIP, LAYER, PLACE], |app, _, args| {
            layer_mut(app, args)?;
            let to: usize = args.need("place")?;
            let layers = &mut app.midi_mut(args)?.layers;
            if to >= layers.len() {
                return Err(format!("there are only {} layers", layers.len()));
            }
            let layer = layers.remove(args.need("layer")?);
            layers.insert(to, layer);
            app.did("Reorder Layers")
        }),
        changes("remove", "takes a layer away", &[CLIP, LAYER], |app, _, args| {
            layer_mut(app, args)?;
            app.midi_mut(args)?.layers.remove(args.need("layer")?);
            app.did("Delete Layer")
        }),
        changes("apply", "writes what a layer does into the notes, all of it or a stretch", &[CLIP, LAYER, FROM, TO], |app, _, args| {
            let (layer, index) = (layer_mut(app, args)?.clone(), args.need::<usize>("layer")?);
            let clip = app.clip_at(args)?;
            let (id, origin) = (clip.id, clip.start - clip.offset);
            let track = app.project.clip_track(id).map(|t| t.id).ok_or("the clip is on no track")?;
            let within = match (args.get("start"), args.get("end")) {
                (Some(start), Some(end)) => Some((start, end)),
                _ => crate::ui::note_layers::apply_range(&app.session, track, origin, &layer),
            };
            let spares: Vec<Uid> = (0..=index).map(|_| app.project.new_id()).collect();
            if !note_ops::bake_layer(app.midi_mut(args)?, index, within, &spares) {
                return Err("the layer is outside that time range".into());
            }
            app.did("Apply Layer")
        }),
        changes("show", "shows the layers in the piano roll, or hides them", &[ON.needed()], |app, _, args| {
            app.session.show_layers = args.on("on");
            done()
        }),
    ],
};

/// From where to where a layer is to go.
fn stretch(args: &Args) -> Result<(f64, f64), String> {
    let (start, end): (f64, f64) = (args.need("start")?, args.need("end")?);
    if end > start { Ok((start, end)) } else { Err("a layer ends after its start".into()) }
}

fn layer_mut<'a>(app: &'a mut App, args: &Args) -> Result<&'a mut NoteLayer, String> {
    let layer: usize = args.need("layer")?;
    app.midi_mut(args)?.layers.get_mut(layer).ok_or_else(|| format!("no layer {layer} (get_clips layers lists them)"))
}

fn set_layer(app: &mut App, _: &eframe::egui::Context, args: &Args) -> Did {
    something(args, &SETTINGS[2..])?;
    let layer = layer_mut(app, args)?;
    layer.grid = args.get("grid").unwrap_or(layer.grid);
    given(&mut layer.settings, args);
    app.did("Layer Settings")
}

/// Puts what is given of a layer's settings in `s`.
fn given(s: &mut LayerSettings, args: &Args) {
    s.ends = args.get("ends").unwrap_or(s.ends);
    s.octaves = args.get("octaves").unwrap_or(s.octaves);
    s.seed = args.get("seed").unwrap_or(s.seed);
    s.pattern = args.get::<String>("pattern").and_then(|key| Pattern::from_key(&key)).unwrap_or(s.pattern);
    s.direction = args.get::<String>("direction").and_then(|key| Direction::from_key(&key)).unwrap_or(s.direction);
    let numbers = [
        (&mut s.strength, "strength"),
        (&mut s.accent, "accent"),
        (&mut s.gate, "gate"),
        (&mut s.gap, "gap"),
        (&mut s.glide, "glide"),
        (&mut s.spread, "spread"),
        (&mut s.ramp, "ramp"),
        (&mut s.velocity, "velocity"),
        (&mut s.pan, "pan"),
        (&mut s.pressure, "pressure"),
        (&mut s.timbre, "timbre"),
    ];
    for (setting, name) in numbers {
        *setting = args.get(name).unwrap_or(*setting);
    }
}
