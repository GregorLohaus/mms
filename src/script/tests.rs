use super::plan::Node;
use super::*;

fn made(script: &str) -> Plan {
    work_out(script).unwrap_or_else(|wrong| panic!("{script}: {wrong:#?}"))
}

fn wrong(script: &str) -> Vec<Problem> {
    work_out(script).expect_err(script)
}

fn at(script: &str) -> Suggestions {
    suggest(&script.replacen('|', "", 1), script.find('|').unwrap())
}

fn names(found: &Suggestions) -> Vec<&str> {
    found.list.iter().map(|s| s.name.as_str()).collect()
}

const ALL_THERE_IS: &str = "
local density = knob('Density', { default = 60, unit = Unit.Percent })
local loud = knob('Loud', { min = 0.2, max = 1, default = 0.5 })
local octaves = knob('Octaves', { min = 1, max = 4, default = 2, whole = true })
local on = switch('Fills', true)
local bass = pattern {
    step = Length.Sixteenth,
    runs = Run.WhileHeld,
    root = Note.C2,
    gate = 0.8,
    steps = {
        play(Note.C2),
        rest,
        play(Note.Eb2:up(Interval.Fifth), { velocity = loud:times(1.2), slide = true, length = beats(1), strikes = 2 }),
        chord({ Note.G2, Note.Bb2:down(Interval.Octave) }, { chance = 0.5 }),
        hold,
    },
}
local melody = generate {
    step = Length.Eighth:dotted(),
    notes = scale { root = Note.C3, kind = Scale.MinorPentatonic, octaves = 2 },
    pick = Pick.Walk { furthest = 2 },
    chance = density,
    rhythm = euclid(5, 8, 1),
    velocity = between(0.4, 0.9),
    repeats = bars(4),
    seed = 4,
}
local song = generate { step = Length.Quarter:triplet(), notes = songScale { from = Note.C3 }, runs = Run.Always, repeats = Length.Whole:times(2) }
local keys = input
    :from(Note.C3)
    :below(Note.C5)
    :where(Each.velocity:above(0.1):both(Each.pitch:below(100)):either(on))
    :arp { order = Order.UpDown, rate = Length.Sixteenth, octaves = octaves, swing = 0.3, hold = false }
    :rhythm({ hit, rest, accent }, Length.Sixteenth)
    :velocity(ramp { from = 0.4, to = 1, over = bars(1) })
    :chance(density)
    :snapToScale()
    :inSongKey(Scale.Minor)
    :scaleSteps(-2)
    :transpose(Interval.OctaveDown:plus(semitones(1)))
    :harmonize { Interval.MajorThird, Interval.Fifth:down() }
    :length(Length.Eighth)
    :delay(Length.Sixteenth)
    :quantize { grid = Length.Sixteenth, amount = 0.5 }
    :echo { every = Length.Eighth, times = 3, fade = 0.6, transpose = Interval.Octave }
    :strum { time = 40, down = true }
    :humanize { timing = 8, velocity = 0.1 }
local hats = keys:where(inBar { number = 4, of = 4 }:opposite()):where(onGrid(Length.Quarter))
    :velocity(sequence { values = { 1, 0.5 }, step = Length.Eighth }:minus(wave { from = 0, to = 0.2, over = bars(2), shape = Shape.Triangle }):plus(Each.beat:times(0.01)))
return merge { bass, melody, song, keys, hats }
";

#[test]
fn all_that_is_declared_is_there_and_plays() {
    let plan = made(ALL_THERE_IS);
    assert_eq!(plan.knobs.len(), 4);
    let params: Vec<_> = plan.knobs.iter().map(|k| k.param()).collect();
    assert_eq!((params[0].name.as_str(), params[0].unit, params[0].denormalize(params[0].value).round()), ("Density", "%", 60.0));
    assert_eq!(params[3].labels.len(), 2);
    assert!(matches!(&plan.nodes[plan.plays], Node::Merge { of } if of.len() == 5));
    // Everything declared by itself is made by the prelude: a name with nothing behind it is nil.
    for ((owner, name), (_, declared)) in &DOCS.of {
        // An interval's or a length's own, not of the table of them.
        if declared.starts_with(&format!("{name}(")) && !owner.is_empty() {
            continue;
        }
        let path = match owner.as_str() {
            "" => name.clone(),
            _ if DOCS.of.contains_key(&(String::new(), owner.clone())) => format!("{owner}.{name}"),
            _ => continue,
        };
        assert!(luau::run(&PRELUDE, &format!("assert({path} ~= nil) return input")).is_ok(), "{path}");
    }
}

#[test]
fn everything_declared_says_what_it_is() {
    for ((owner, name), (said, _)) in &DOCS.of {
        let plain = ["Length", "Shape", "Note", "Scale", "RampOptions", "WaveOptions"].contains(&owner.as_str());
        assert!(!said.is_empty() || plain, "{owner} {name}");
    }
    assert_eq!(about("Notes", "transpose").unwrap(), ("Moves them up, or down with an interval that goes down.", "transpose(by: Interval): Notes"));
    assert_eq!(about("", "bars").unwrap().1, "bars(count: number): Span");
}

#[test]
fn what_is_wrong_is_said_where_it_is() {
    for (script, there, said) in [
        ("return input:below(Length.Eighth)", "Length.Eighth", "'Pitch'"),
        ("return input:arp { rate = '1/16' }", "'1/16'", "'Length'"),
        ("return input:arp { rate = Length.Eighth, octavs = 2 }", "octavs", "octavs"),
        ("return input:transpose(Interval.Fith)", "Fith", "Fith"),
        ("return pattern { step = Length.Eighth, steps = { play(Note.C2), Note.C2 } }", "Note.C2", "Pitch"),
        ("return input:transpose(Interval.)", "Interval", "missing"),
        ("return input:transpose(Interval.Fith)", "", "'Fith' isn't in there"),
        ("return input:rhythm { play(Note.C2) }", "play(Note.C2)", "Beat"),
        ("return input:delay(beats(0))", "", "more than 0"),
        ("return 'C2'", "", "returning its notes"),
        ("local a = input", "", "returning its notes"),
        ("local a = knob('A', { default = 0 })\nlocal b = knob('A', { default = 0 })\nreturn input", "knob('A'", "two knobs"),
        ("return input:velocity(knob('A', { default = 3 }))", "knob", "between its min and its max"),
        ("return input:arp { rate = bars(1) }", "bars(1)", "'Length'"),
        ("return input:chance(math.random())", "math.random", "the same each time"),
        ("while true do end", "while", "too long"),
    ] {
        let found = wrong(script);
        assert!(found.iter().any(|p| script[p.at.clone()].contains(there) && p.text.contains(said)), "{script}: {found:#?}");
    }
    // One that is made of too much says so, and doesn't take the app with it.
    assert!(wrong("local v = Each.velocity for i = 1, 100 do v = v:times(0.9) end return input:velocity(v)")[0].text.contains("too much"));
    assert!(wrong("local n = input for i = 1, 100 do n = n:delay(beats(1)) end return n")[0].text.contains("64 at the most"));
    assert!(!wrong(&"(".repeat(5000)).is_empty());
}

#[test]
fn what_goes_there_is_suggested_first() {
    assert_eq!(names(&at("return input:below(Note.|)"))[0], "C3");
    assert!(names(&at("return input:below(Note.E|)")).iter().take(8).all(|n| n.starts_with('E')));
    assert_eq!(names(&at("return input:arp { | }")), ["gate", "hold", "octaves", "order", "rate", "swing"]);
    assert_eq!(names(&at("return input:arp { rate = | }")), ["Length"]);
    assert_eq!(names(&at("return input:arp { order = Order.Up, rate = L|"))[0], "Length");
    assert_eq!(names(&at("return input:transpose(|)")), ["Interval", "semitones"]);
    let steps = at("return pattern { step = Length.Eighth, steps = { | } }");
    assert_eq!(names(&steps), ["chord", "hold", "play", "rest"]);
    assert_eq!(names(&at("return input:rhythm { hit, | }")), ["accent", "hit", "rest"]);
    let spans = at("return input:delay(|)");
    assert_eq!(names(&spans), ["Length", "bars", "beats"]);
    assert_eq!(names(&at("return input:tr|"))[0], "transpose");
    assert!(names(&at("return |")).contains(&"input"));
    let melody = at("local melody = input\nreturn mel|");
    assert_eq!(names(&melody)[0], "melody");
    for script in ["return input:|", "return input:arp { rate = Length.Eighth }:|"] {
        let found = at(script);
        assert!(names(&found).contains(&"velocity") && found.list.iter().all(|s| about(&s.owner, &s.name).is_some()), "{script}: {found:?}");
    }
    let (place, said, _) = word_at("return input:transpose(Interval.Octave)", 15).unwrap();
    assert_eq!((place, said), (13..22, "Moves them up, or down with an interval that goes down."));
    assert!(word_at("return Length.Eighth", 9).is_some());
}

#[test]
fn what_the_guide_shows_plays() {
    let shown: Vec<_> = GUIDE.split("```lua\n").skip(1).map(|code| code.split("```").next().unwrap()).collect();
    assert!(shown.len() >= 2);
    shown.into_iter().for_each(|script| drop(made(script)));
}
