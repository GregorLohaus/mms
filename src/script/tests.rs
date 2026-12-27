use super::plan::Node;
use super::*;

fn made(script: &str) -> Plan {
    Language::Notes.work_out(script).unwrap_or_else(|wrong| panic!("{script}: {wrong:#?}")).notes().unwrap().clone()
}

fn wrong(script: &str) -> Vec<Problem> {
    Language::Notes.work_out(script).expect_err(script)
}

fn at(script: &str) -> Suggestions {
    Language::Notes.suggest(&script.replacen('|', "", 1), script.find('|').unwrap())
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
}

#[test]
fn all_that_is_declared_is_made() {
    for (language, first) in [(Language::Notes, "Notes"), (Language::Sound, "Sound"), (Language::Instrument, "Voice")] {
        let tongue = language.tongue();
        let gives = if language == Language::Instrument { "return instrument { voice = function(note) return struck { pitch = note.pitch } end }" } else { "return input" };
        assert!(tongue.docs.of.keys().any(|(owner, _)| owner == first));
        // Everything declared by itself is made by the prelude: a name with nothing behind it is nil.
        for ((owner, name), (_, declared)) in &tongue.docs.of {
            // An interval's or a length's own, not of the table of them.
            if declared.starts_with(&format!("{name}(")) && !owner.is_empty() {
                continue;
            }
            let path = match owner.as_str() {
                "" => name.clone(),
                _ if tongue.docs.of.contains_key(&(String::new(), owner.clone())) => format!("{owner}.{name}"),
                _ => continue,
            };
            assert!(luau::run(&tongue.prelude, &format!("assert({path} ~= nil) {gives}")).is_ok(), "{path}");
        }
    }
}

#[test]
fn everything_declared_says_what_it_is() {
    for ((owner, name), (said, _)) in NOTES.docs.of.iter().chain(&SOUND.docs.of).chain(&INSTRUMENT.docs.of) {
        let plain = ["Length", "Shape", "Note", "Scale", "RampOptions", "WaveOptions"].contains(&owner.as_str());
        assert!(!said.is_empty() || plain, "{owner} {name}");
    }
    assert_eq!(Language::Notes.about("Notes", "transpose").unwrap(), ("Moves them up, or down with an interval that goes down.", "transpose(by: Interval): Notes"));
    assert_eq!(Language::Notes.about("", "bars").unwrap().1, "bars(count: number): Span");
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
    assert_eq!(names(&spans), ["Length", "bars", "beats", "milliseconds", "seconds"]);
    assert_eq!(names(&at("return input:tr|"))[0], "transpose");
    assert!(names(&at("return |")).contains(&"input"));
    let melody = at("local melody = input\nreturn mel|");
    assert_eq!(names(&melody)[0], "melody");
    for script in ["return input:|", "return input:arp { rate = Length.Eighth }:|"] {
        let found = at(script);
        assert!(names(&found).contains(&"velocity") && found.list.iter().all(|s| Language::Notes.about(&s.owner, &s.name).is_some()), "{script}: {found:?}");
    }
    let (place, said, _) = Language::Notes.word_at("return input:transpose(Interval.Octave)", 15).unwrap();
    assert_eq!((place, said), (13..22, "Moves them up, or down with an interval that goes down."));
    assert!(Language::Notes.word_at("return Length.Eighth", 9).is_some());
}

#[test]
fn what_the_guide_shows_plays() {
    let shown: Vec<_> = Language::Notes.guide().split("```lua\n").skip(1).map(|code| code.split("```").next().unwrap()).collect();
    assert!(shown.len() >= 2);
    shown.into_iter().for_each(|script| drop(made(script)));
    let shown: Vec<_> = Language::Sound.guide().split("```lua\n").skip(1).map(|code| code.split("```").next().unwrap()).collect();
    assert!(shown.len() >= 3);
    shown.into_iter().for_each(|script| drop(sound(script)));
}

fn sound(script: &str) -> sound::Plan {
    Language::Sound.work_out(script).unwrap_or_else(|wrong| panic!("{script}: {wrong:#?}")).sound().unwrap().clone()
}

/// Every effect with all that may be said of it, so each names parameters its device has.
#[test]
fn every_effect_takes_all_it_says_it_does() {
    let all = "
local k = knob('K', { default = 0.5 })
return input:saturate { drive = k, colour = Colour.Tube, bias = k, tone = k }
    :distort { drive = k, shape = Distortion.Crush, bias = k, tone = k:sweep(200, 9000) }
    :compress { threshold = k:times(-20), ratio = 3, attack = k, release = k, knee = k, makeup = true, key = sidechain }
    :limit { ceiling = -1, gain = k, release = k }
    :gate { threshold = -50, attack = k, hold = k, release = k, range = k, key = input }
    :punch { attack = k, sustain = k }
    :chorus { rate = k, depth = k, delay = k, voices = 4, feedback = k }
    :phaser { rate = k, depth = k, centre = k, feedback = k, stages = 12 }
    :rotary { fast = switch('Fast', false), drive = k }
    :reverb { decay = k, size = k, damping = k, predelay = k, lowCut = k, highCut = k }
    :pitch { by = k, mode = Pitching.Voice, keepFormants = k }
    :shift(k)
    :ladder { cutoff = 500, resonance = k }";
    let plan = sound(all);
    let effects: Vec<_> = plan.nodes.iter().filter_map(|n| if let sound::Node::Effect(e) = n { Some(e) } else { None }).collect();
    assert_eq!(effects.len(), 12);
    // As late as all of them, one after the other, as each device says by itself.
    assert_eq!(plan.latency(44100.0), effects.iter().map(|e| e.device.builtin_latency(44100.0)).sum::<u32>());
    let chosen = |name: &str, param: &str| {
        let d = &effects.iter().find(|e| e.device.name == name).unwrap().device;
        d.params.iter().find(|p| p.name == param).unwrap().written()
    };
    assert_eq!([chosen("Saturator", "Mode"), chosen("Chorus", "Voices"), chosen("Phaser", "Stages"), chosen("Pitch Shifter", "Mode")], ["Tube", "4", "12", "Voice"]);
}

#[test]
fn what_is_wrong_in_an_audio_script_is_said_too() {
    for (script, there, said) in [
        ("return input:lowpass { cutof = 200 }", "cutof", "cutof"),
        ("return input:transpose(Interval.Octave)", "transpose", "transpose"),
        ("return input:reverb { decay = '3 s' }", "'3 s'", "number"),
        ("return input:phaser { stages = 5 }", "", "even number"),
        ("return input:chorus { voices = 9 }", "", "1 to 4"),
        ("return input:feedback { time = beats(1), amount = 1, through = function(loop) return 3 end }", "3", "Sound"),
        ("return 3", "", "returning its sound"),
        ("local s = input for i = 1, 5 do s = s:reverb {} end return s", "", "4 at the most"),
        ("local s = input for i = 1, 100 do s = s:gain(1) end return s", "", "64 at the most"),
    ] {
        let found = Language::Sound.work_out(script).expect_err(script);
        assert!(found.iter().any(|p| script[p.at.clone()].contains(there) && p.text.contains(said)), "{script}: {found:#?}");
    }
    let found = Language::Sound.suggest("return input:", 13);
    assert!(names(&found).contains(&"reverb") && !names(&found).contains(&"arp"), "{found:?}");
}

fn instrument(script: &str) -> instrument::Plan {
    Language::Instrument.work_out(script).unwrap_or_else(|wrong| panic!("{script}: {wrong:#?}")).instrument().unwrap().clone()
}

#[test]
fn an_instrument_takes_all_it_says_it_does() {
    let all = "
local k = knob('K', { default = 0.5 })
return instrument {
    voices = 4,
    play = Playing.Legato,
    glide = k * 100,
    voice = function(note)
        local env = envelope { attack = k, hold = 1, decay = note.velocity * 200, sustain = k, release = k, curve = k, repeats = true }
        local swing = lfo { rate = 5, from = -0.1, to = 0.1 } * env
        local up = (note.pitch + swing - Interval.Octave):plus(semitones(3)):minus(k)
        local move = sine { pitch = up:partial(3.5), feedback = k, start = 0.25 }
        local waves = mix {
            sine { pitch = up, unison = 3, detune = k, spread = k, fm = move, depth = env * 4 - 1 },
            triangle { pitch = note.pitch }, saw { pitch = 440 }, square { pitch = note.pitch, width = 0.3 + swing },
            wavetable { table = Wavetable.Sync, pitch = note.pitch, position = env },
            noise():bandpass { cutoff = note.pitch:hertz() * 2, resonance = 0.9 },
        }
        local rings = struck { pitch = note.pitch, shape = Struck.Bowl, decay = k, damping = k, position = k, hardness = note.velocity, bend = k }
        local low, high = waves:split(400)
        return mix { low, high:drive(k):fold(env), rings:gain(-3), pluck { pitch = note.pitch, decay = k, damping = k, stiffness = k, position = k, hardness = k, driven = noise():amp { decay = 10 } } }
            :ladder { cutoff = 100 + 4000 * env / 2, resonance = k }:pan(-swing + note:random(-0.5, 0.5)):when(note.slide:above(0.1)):amp { by = note.pressure + note.octave * 0.1 }
    end,
    after = function(sound)
        return mix { sound, sound:reverb {}:level(k), sound:feedback { time = Length.Eighth, amount = 0.3 } }:when(sound:envelope {}:above(0))
    end,
}";
    let plan = instrument(all);
    assert_eq!((plan.voices, plan.play, plan.knobs.len(), plan.folds), (4, 2, 1, true));
    // Those of the notes alone are the notes', and what is after is not in them.
    assert!(plan.after.unwrap().parts().count() < 10 && plan.ends.len() == 2);
    instrument(Language::Instrument.starter());
}

#[test]
fn an_instrument_reads_samples() {
    let plan = instrument("
local one, two = sample('One'), sample('Two')
local k = knob('K', { default = 0.5 })
return instrument { voice = function(note)
    return mix {
        one:play { pitch = note.pitch, speed = k, from = note:random(0, k), to = 0.9, loop = Looping.BackAndForth, loopFrom = 0.2, loopTo = 0.6, fade = 5 }:amp {},
        one:play { backwards = true, from = k },
        two:grains { position = envelope { attack = 900 }, pitch = 220, speed = k, size = k * 100, density = k, spray = k, jitter = k, unison = 4, detune = k }:amp {},
    }
end }");
    let names: Vec<_> = plan.knobs.iter().map(|k| k.param().name).collect();
    assert_eq!(names, ["K", "One Root", "Two Root"], "a knob for the key of each played at a pitch");
    assert_eq!(plan.samples.iter().map(|s| (s.name.as_str(), s.root)).collect::<Vec<_>>(), [("One", Some(1)), ("Two", Some(2))]);
    assert_eq!((plan.reads.len(), plan.reads.iter().map(|r| r.slot).collect::<Vec<_>>(), plan.bare.len(), plan.reads[1].to), (3, vec![0, 0, 1], 1, 0.0));
}

#[test]
fn what_is_wrong_in_an_instrument_is_said() {
    let voice = |of: &str| format!("return instrument {{ voice = function(note) return {of} end }}");
    let after = |of: &str| format!("return instrument {{ voice = function(note) return struck {{ pitch = note.pitch }} end, after = function(sound) return {of} end }}");
    for (script, there, said) in [
        (voice("saw { pich = note.pitch }"), "pich", "pich"),
        (voice("saw { pitch = note.pitch }:reverb {}"), "reverb", "reverb"),
        (voice("saw { pitch = Interval.Octave }:amp {}"), "", "Interval"),
        (voice("note.pitch"), "", "Voice"),
        (voice("saw { pitch = note.pitch, unison = 9 }:amp {}"), "", "1 to 8"),
        (voice("saw { pitch = note.pitch }"), "", "never end"),
        (after("noise()"), "noise", "Sound"),
        (after("mix { sound, noise() }"), "", "Voice"),
        ("local v = nil\nreturn instrument { voice = function(note) v = note.velocity return struck { pitch = note.pitch } end, after = function(sound) return sound:level(v :: any) end }".into(), "", "one of them"),
        (voice("sample('A'):grains {}"), "", "never end"),
        (voice("sample('A'):play { loop = Looping.Round }"), "", "never end"),
        (voice("sample('A'):play { loop = Looping.Round, backwards = true }:amp {}"), "", "doesn't loop"),
        (voice("sample('A'):play { to = 2 }"), "", "from 0"),
        (voice("mix { sample('A'):play {}, sample('A'):play {} }"), "", "two samples"),
        (voice("sample('A')"), "", "Voice"),
        ("return 3".into(), "", "instrument"),
        ("return instrument { voices = 20, voice = function(note) return struck { pitch = note.pitch } end }".into(), "", "1 to 16"),
        ("return instrument { voice = function(note) local s = saw { pitch = note.pitch } for i = 1, 40 do s = s:gain(1) end return s:amp {} end }".into(), "", "32 at the most"),
        ("return instrument { voice = function(note) local s = saw { pitch = note.pitch, unison = 8 } for i = 1, 4 do s = mix { s, saw { pitch = note.pitch, unison = 8 } } end return s:amp {} end }".into(), "", "waves"),
    ] {
        let found = Language::Instrument.work_out(&script).expect_err(&script);
        assert!(found.iter().any(|p| script[p.at.clone()].contains(there) && p.text.contains(said)), "{script}: {found:#?}");
    }
}

#[test]
fn an_instrument_is_suggested_as_it_is_written() {
    let at = |script: &str| Language::Instrument.suggest(&script.replacen('|', "", 1), script.find('|').unwrap());
    let within = |of: &str| at(&format!("return instrument {{ voice = function(note) return {of} end }}"));
    let has = |found: &Suggestions, all: &[&str], none: &[&str]| {
        let names = names(found);
        assert!(all.iter().all(|n| names.contains(n)) && !none.iter().any(|n| names.contains(n)) && !names.iter().any(|n| n.starts_with("__")), "{names:?}");
    };
    has(&at("return instrument { | }"), &["voice", "after", "voices", "glide"], &["pitch"]);
    has(&within("saw { pitch = note.pitch }:|"), &["lowpass", "amp", "drive"], &["reverb", "feedback"]);
    has(&within("note.|"), &["pitch", "velocity"], &["voice"]);
    has(&within("note.pitch:|"), &["partial", "hertz"], &["times"]);
    has(&within("square { | }"), &["pitch", "width", "unison"], &["attack"]);
    has(&within("struck { shape = | }"), &["Struck"], &["Playing"]);
    has(&within("mix { | }"), &["saw", "struck"], &[]);
    assert_eq!(names(&within("mix { str| }"))[0], "struck");
    assert_eq!(names(&within("mix { Str| }"))[0], "Struck");
    has(&within("sample('A'):|"), &["play", "grains"], &["lowpass"]);
    has(&within("sample('A'):play { | }"), &["pitch", "from", "loop", "backwards"], &["density"]);
    has(&within("sample('A'):play { loop = | }"), &["Looping"], &["Playing"]);
    has(&at("return instrument { voice = function(note) return noise():amp {} end, after = function(sound) return sound:| end }"), &["reverb", "lowpass"], &["amp"]);
}

/// Numbers that move are reckoned with as numbers are, in every language.
#[test]
fn signs_do_what_the_methods_do() {
    let by = |of: &str| sound(&format!("local k = knob('K', {{ default = 0.5 }})\nreturn input:level({of})")).nodes[2].clone();
    for (signs, methods) in [("k * 0.5 + 1", "k:times(0.5):plus(1)"), ("2 * k", "k:times(2)"), ("k - k", "k:minus(k)"), ("-k / 2", "k:times(-1):times(0.5)")] {
        let (a, b) = (by(signs), by(methods));
        assert!(a == b || signs == "2 * k", "{signs}: {a:?}");
    }
    made("return input:transpose(Interval.Octave + -Interval.Fifth)");
    assert!(Language::Sound.work_out("return input:level(input * 2)").is_err());
}

#[test]
fn the_guide_to_instruments_shows_what_works() {
    let shown: Vec<_> = Language::Instrument.guide().split("```lua\n").skip(1).map(|code| code.split("```").next().unwrap()).collect();
    assert!(shown.len() >= 2);
    shown.into_iter().for_each(|code| drop(instrument(code)));
}
