//! The notes of MIDI clips and the layers of effects over them.

use eframe::egui;
use serde_json::Value;

use super::{App, CLIP, Gives, ON, Reply, Run, changes};
use crate::mcp::tool::{Args, Kind, Param, Tool};
use crate::model::note_ops::{Direction, LayerKind, Pattern};
use crate::model::{AutomationShape, ExpressionKind};

const NOTE: Param = Param::new("note", Kind::Id, "A note's id in its clip (get_clips notes)").needed();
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
const PAN: Param = Param::new("pan", Kind::within(-1.0, 1.0), "From left (-1) to right (1)").needed();
const GRID: Param = Param::new("grid", Kind::Number { least: 0.015625, most: 64.0, unit: "beats" }, "How far apart its steps are: 0.25 is a sixteenth");
const LANE: Param = Param::new("lane", Kind::Choice(|| crate::session::NoteLane::ALL.into_iter().map(|l| l.key()).collect()), "What the bars under the notes are").needed();

pub static NOTES: Tool<Run> = Tool {
    name: "notes",
    title: "Notes",
    about: "Changes the notes of a MIDI clip, and how the piano roll shows them. get_clips notes tells them.",
    open: false,
    actions: &[
        changes("quantize", "moves the selected notes, or else all, to the grid", &[CLIP, GRID], Run::Says("notes-edit {clip} quantize {grid}", Gives::Number("notes"))),
        changes("arpeggiate", "plays the notes of chords one after another", &[CLIP, GRID], Run::Says("notes-edit {clip} arpeggiate {grid}", Gives::Number("notes"))),
        changes("legato", "makes each note reach the next", &[CLIP], Run::Says("notes-edit {clip} legato", Gives::Number("notes"))),
        changes("cut", "cuts a note in two; gives the second one's id", &[CLIP, NOTE, AT], Run::Says("note-cut {clip} {note} {at}", Gives::Number("note"))),
        changes("express", "draws how a note's pitch, pressure or timbre changes while it sounds", &[CLIP, NOTE, WHAT, CURVE], Run::Does(express)),
        changes("pan", "puts a note left or right", &[CLIP, NOTE, PAN], Run::Says("note-pan {clip} {note} {pan}", Gives::Nothing)),
        changes("show_lane", "picks what the bars under the notes are", &[LANE], Run::Says("note-lane {lane}", Gives::Nothing)),
        changes("show_expression", "shows the expression curves over the notes, or hides them", &[ON.needed()], Run::Says("show-expression {on}", Gives::Nothing)),
        changes("edit_expression", "has the mouse draw one of the expression curves", &[ON.needed(), Param { needed: false, ..WHAT }], Run::Does(edit_expression)),
        changes("fold", "shows only the rows of the piano roll that are of use: named notes, the scale's, and those there are notes on", &[ON.needed()], Run::Says("fold {on}", Gives::Nothing)),
    ],
};

fn express(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    let mut words = app.words("note-expression {clip} {note} {expression}", args)?;
    match args.get::<Vec<Value>>("curve") {
        None => words.push("off".into()),
        Some(points) => words.extend(points.iter().map(|p| {
            let shape = p["shape"].as_str().map_or(String::new(), |s| format!(":{s}"));
            format!("{}:{}{shape}", p["at"], p["value"])
        })),
    }
    app.say(ctx, &words, Gives::Nothing)
}

fn edit_expression(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    if args.raw("expression").is_some() {
        app.say(ctx, &app.words("note-curve {expression}", args)?, Gives::Nothing)?;
    }
    app.say(ctx, &app.words("expression-edit {on}", args)?, Gives::Nothing)
}

const LAYER: Param = Param::new("layer", Kind::INDEX, "A layer's index in the clip (get_clips layers)").needed();
const KIND: Param = Param::new("kind", Kind::Choice(|| LayerKind::ALL.into_iter().map(|k| k.key()).collect()), "What it does to the notes under it").needed();
const START: Param = Param::new("start", Kind::from_zero("beats of the content"), "Where it starts").needed();
const END: Param = Param::new("end", Kind::from_zero("beats of the content"), "Where it ends").needed();
const FROM: Param = Param { needed: false, ..START };
const TO: Param = Param { needed: false, ..END };
const PLACE: Param = Param::new("place", Kind::INDEX, "The index it goes to").needed();

/// What a layer has to set, by what the socket calls it.
const SETTINGS: &[Param] = &[
    CLIP,
    LAYER,
    GRID,
    Param::new("strength", Kind::within(0.0, 1.0), "quantize: how far notes go to the grid"),
    Param::new("ends", Kind::Flag, "quantize: the ends of notes too"),
    Param::new("pattern", Kind::Choice(|| Pattern::ALL.into_iter().map(|p| p.key()).collect()), "quantize: where the grid's steps are"),
    Param::new("accent", Kind::within(0.0, 1.0), "quantize: how far velocities follow the pattern's accents"),
    Param::new("direction", Kind::Choice(|| Direction::ALL.into_iter().map(|d| d.key()).collect()), "arpeggiate and strum: the order of the notes"),
    Param::new("octaves", Kind::count(1, 4), "arpeggiate: over how many octaves"),
    Param::new("gate", Kind::within(0.05, 1.0), "arpeggiate: how much of a step a note lasts"),
    Param::new("gap", Kind::Number { least: -0.25, most: 0.25, unit: "beats" }, "legato: between a note and the next"),
    Param::new("glide", Kind::within(0.05, 1.0), "slide: how much of a note the slide takes"),
    Param::new("spread", Kind::Number { least: 0.0, most: 0.25, unit: "beats" }, "strum: from one note to the next"),
    Param::new("ramp", Kind::within(-0.5, 0.5), "strum: how much louder the last note is than the first"),
    Param::new("velocity", Kind::within(0.0, 0.5), "humanize: how far velocities stray"),
    Param::new("pan", Kind::within(0.0, 0.5), "humanize: how far notes stray to the sides"),
    Param::new("pressure", Kind::within(0.0, 0.5), "humanize: how far pressure strays"),
    Param::new("timbre", Kind::within(0.0, 0.5), "humanize: how far timbre strays"),
    Param::new("seed", Kind::count(0, u32::MAX as i64), "humanize: another number strays otherwise"),
];

pub static LAYERS: Tool<Run> = Tool {
    name: "note_layers",
    title: "Layers of note effects",
    about: "Puts effects over a stretch of a MIDI clip's notes that change what plays and leave the notes as they are drawn. get_clips layers tells them.",
    open: false,
    actions: &[
        changes("add", "adds a layer on top of the others", &[CLIP, KIND, START, END, GRID], Run::Says("note-layer {clip} add {kind} {start} {end} {grid}", Gives::Nothing)),
        changes("move", "has a layer cover another stretch", &[CLIP, LAYER, START, END], Run::Says("note-layer {clip} move {layer} {start} {end}", Gives::Nothing)),
        changes("set", "changes what is given of a layer's settings; each says which kinds have it", SETTINGS, Run::Does(set_layer)),
        changes("toggle", "turns a layer off, or on again", &[CLIP, LAYER], Run::Says("note-layer {clip} toggle {layer}", Gives::Nothing)),
        changes("order", "moves a layer up or down among the others", &[CLIP, LAYER, PLACE], Run::Says("note-layer {clip} order {layer} {place}", Gives::Nothing)),
        changes("remove", "takes a layer away", &[CLIP, LAYER], Run::Says("note-layer {clip} remove {layer}", Gives::Nothing)),
        changes("apply", "writes what a layer does into the notes, all of it or a stretch", &[CLIP, LAYER, FROM, TO], Run::Says("note-layer {clip} apply {layer} {start} {end}", Gives::Nothing)),
        changes("show", "shows the layers in the piano roll, or hides them", &[ON.needed()], Run::Says("show-layers {on}", Gives::Nothing)),
    ],
};

fn set_layer(app: &mut App, ctx: &egui::Context, args: &Args) -> Result<Reply, String> {
    let given: Vec<&str> = SETTINGS.iter().skip(2).map(|p| p.name).filter(|name| args.raw(name).is_some()).collect();
    if given.is_empty() {
        return Err("nothing to set was given".into());
    }
    for name in given {
        let words = app.words(&format!("note-layer {{clip}} set {{layer}} {name} {{{name}}}"), args)?;
        app.say(ctx, &words, Gives::Nothing)?;
    }
    Ok(serde_json::json!({ "done": true }).into())
}
