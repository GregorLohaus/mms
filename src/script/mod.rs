//! Scripts: what a Script, an Audio Script and an Instrument Script play, written in Luau (Lua with types). A script runs
//! once, when it is changed, and never while anything plays: what it calls only notes down what is to
//! happen, and what comes of it, a plan, is what the audio thread plays. So a script can't be too slow,
//! nor play otherwise in a render than live.
//!
//! There are three kinds, `Language`: one makes notes (`plan`), one is an effect on a sound (`sound`)
//! and one an instrument (`instrument`). All say things with the same knobs, lengths and movements
//! (`common.luau`, `value`), the last two do the same things to sounds (`effects.luau`), and each has its
//! own beside them (`notes.luau`, `sound.luau`, `instrument.luau`). What a script may use is declared in
//! the `.d.luau` next to those, which it is checked against and suggestions come from. A script says things by
//! name (`Note.C3`, `Length.Eighth`), so that everything it can say is suggested and what isn't there is
//! underlined; text is only for the names of knobs.

pub mod instrument;
pub mod plan;
pub mod sound;
pub mod value;

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

pub use luau::{Kind, Problem, Suggestion, Suggestions};
pub use plan::Plan;

use crate::model::scale::ScaleKind;

/// The most a script is, in bytes.
pub const LONGEST: usize = 64 << 10;

/// What a script is written for, which says what it may use.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    /// It makes notes, and does things to those that come in.
    Notes,
    /// It is an effect on a sound.
    Sound,
    /// It is an instrument: it says what a note sounds like.
    Instrument,
}

/// What there is of a language.
struct Tongue {
    definitions: String,
    prelude: String,
    checker: Mutex<luau::Checker>,
    docs: Docs,
    /// What came of the scripts met lately: a project's are asked for again each time it changes.
    made: Mutex<HashMap<Arc<str>, Arc<Made>>>,
}

impl Tongue {
    fn new(definitions: String, prelude: String) -> Self {
        let checker = luau::Checker::new(&definitions).unwrap_or_else(|wrong| panic!("the definitions: {wrong:?}"));
        Self { docs: Docs::of(&definitions), definitions, prelude, checker: Mutex::new(checker), made: Mutex::default() }
    }
}

/// The names of the keys, each with its MIDI note: C3 is 60, Cs3 and Db3 the one above it, and C_1 the
/// C of octave -1.
fn keys() -> impl Iterator<Item = (String, u8)> {
    const NAMES: [(&str, u8); 17] = [("C", 0), ("Cs", 1), ("Db", 1), ("D", 2), ("Ds", 3), ("Eb", 3), ("E", 4), ("F", 5), ("Fs", 6), ("Gb", 6), ("G", 7), ("Gs", 8), ("Ab", 8), ("A", 9), ("As", 10), ("Bb", 10), ("B", 11)];
    (0..11u8).flat_map(|octave| NAMES.map(|(name, over)| (octave, name, 12 * octave + over))).filter(|(.., key)| *key < 128).map(|(octave, name, key)| {
        let octave = octave as i32 - 2;
        (if octave < 0 { format!("{name}_{}", -octave) } else { format!("{name}{octave}") }, key)
    })
}

fn scale_name(kind: ScaleKind) -> String {
    kind.label().replace(' ', "")
}

static NOTES: LazyLock<Tongue> = LazyLock::new(|| {
    let mut text = format!("{}\n{}", include_str!("common.d.luau"), include_str!("notes.d.luau"));
    text.push_str("\n--- The keys of the keyboard, C3 in its middle: Cs3 and Db3 are the black key over it, C_1 is C-1.\ndeclare Note: {\n");
    keys().for_each(|(name, _)| text.push_str(&format!("    {name}: Pitch,\n")));
    text.push_str("}\n\n--- The scales.\ndeclare Scale: {\n");
    ScaleKind::ALL.into_iter().for_each(|kind| text.push_str(&format!("    {}: ScaleKind,\n", scale_name(kind))));
    text.push_str("}\n");
    let keys: Vec<String> = keys().map(|(name, key)| format!("{name}={key}")).collect();
    let scales: Vec<String> = ScaleKind::ALL.into_iter().map(|kind| format!("{}={{{}}}", scale_name(kind), kind.intervals().iter().map(u8::to_string).collect::<Vec<_>>().join(","))).collect();
    Tongue::new(text, format!("{}local NOTES, SCALES = {{{}}}, {{{}}}\n{}", include_str!("common.luau"), keys.join(","), scales.join(","), include_str!("notes.luau")))
});

/// The tongue of what does things to sounds, `own` its own definitions and `prelude` what they do.
fn of_sounds(own: &str, prelude: &str) -> Tongue {
    // What is done to a sound and to a note's is declared once.
    let filled = |text: &str, of: &str| text.replace("    @parts\n", &include_str!("parts.d.luau").replace("Itself", of));
    let own = filled(own, "Voice").replace("    @wave\n", include_str!("wave.d.luau")).replace("    @stages\n", include_str!("stages.d.luau"));
    let definitions = format!("{}\n{}\n{own}", include_str!("common.d.luau"), filled(include_str!("effects.d.luau"), "Sound"));
    Tongue::new(definitions, format!("{}{}{prelude}", include_str!("common.luau"), include_str!("effects.luau")))
}

static SOUND: LazyLock<Tongue> = LazyLock::new(|| of_sounds(include_str!("sound.d.luau"), include_str!("sound.luau")));
static INSTRUMENT: LazyLock<Tongue> = LazyLock::new(|| of_sounds(include_str!("instrument.d.luau"), include_str!("instrument.luau")));

/// What a script says.
#[derive(Clone, PartialEq, Debug)]
pub enum Said {
    Notes(Plan),
    Sound(sound::Plan),
    Instrument(instrument::Plan),
}

impl Said {
    pub fn knobs(&self) -> &[value::Knob] {
        match self {
            Said::Notes(plan) => &plan.knobs,
            Said::Sound(plan) => &plan.knobs,
            Said::Instrument(plan) => &plan.knobs,
        }
    }

    pub fn notes(&self) -> Option<&Plan> {
        if let Said::Notes(plan) = self { Some(plan) } else { None }
    }

    pub fn sound(&self) -> Option<&sound::Plan> {
        if let Said::Sound(plan) = self { Some(plan) } else { None }
    }

    pub fn instrument(&self) -> Option<&instrument::Plan> {
        if let Said::Instrument(plan) = self { Some(plan) } else { None }
    }

    /// How late what it says makes its sound at the rate `rate`, in samples.
    pub fn latency(&self, rate: f32) -> u32 {
        match self {
            Said::Notes(_) => 0,
            Said::Sound(plan) => plan.latency(rate),
            Said::Instrument(plan) => plan.latency(rate),
        }
    }
}

/// What came of a script: what it says, or all that is wrong in it.
pub type Made = Result<Said, Vec<Problem>>;

const KEPT: usize = 256;

impl Language {
    pub const ALL: [Self; 3] = [Language::Notes, Language::Sound, Language::Instrument];

    /// The one the built-in device `name` is written in, if it is.
    pub fn of(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.device() == name)
    }

    /// The device written in it.
    pub fn device(self) -> &'static str {
        match self {
            Language::Notes => "Script",
            Language::Sound => "Audio Script",
            Language::Instrument => "Instrument Script",
        }
    }

    /// What its device is new: what comes in goes through as it is, and an instrument plays.
    pub fn starter(self) -> &'static str {
        match self {
            Language::Notes => "-- Notes go through as they are. Type a colon after input to see what can be done to them.\nreturn input\n",
            Language::Sound => "-- The sound goes through as it is. Type a colon after input to see what can be done to it.\nreturn input\n",
            Language::Instrument => include_str!("starter.luau"),
        }
    }

    /// How a script is written, for one who reads it before the definitions: an agent.
    pub fn guide(self) -> &'static str {
        match self {
            Language::Notes => include_str!("notes.md"),
            Language::Sound => include_str!("sound.md"),
            Language::Instrument => include_str!("instrument.md"),
        }
    }

    /// All a script may use, as it is declared.
    pub fn definitions(self) -> &'static str {
        &self.tongue().definitions
    }

    fn tongue(self) -> &'static Tongue {
        match self {
            Language::Notes => &NOTES,
            Language::Sound => &SOUND,
            Language::Instrument => &INSTRUMENT,
        }
    }

    /// Checks and runs `script`.
    pub fn make(self, script: &Arc<str>) -> Arc<Made> {
        let known = &self.tongue().made;
        if let Some(made) = known.lock().unwrap_or_else(PoisonError::into_inner).get(script) {
            return made.clone();
        }
        let made = Arc::new(self.work_out(script));
        let mut all = known.lock().unwrap_or_else(PoisonError::into_inner);
        if all.len() >= KEPT {
            all.clear();
        }
        all.insert(script.clone(), made.clone());
        made
    }

    /// What is wrong in `script` before it runs.
    fn check(self, script: &str) -> Vec<Problem> {
        self.tongue().checker.lock().unwrap_or_else(PoisonError::into_inner).check(script).into_iter().map(plainly).collect()
    }

    fn work_out(self, script: &str) -> Made {
        let whole = |text: String| vec![Problem { at: 0..0, line: 1, text }];
        if script.len() > LONGEST {
            return Err(whole(format!("A script is {} KB at the most", LONGEST >> 10)));
        }
        let wrong = self.check(script);
        if !wrong.is_empty() {
            return Err(wrong);
        }
        let text = luau::run(&self.tongue().prelude, script).map_err(|p| vec![p])?;
        match self {
            Language::Notes => Plan::read(&text).map(Said::Notes),
            Language::Sound => sound::Plan::read(&text).map(Said::Sound),
            Language::Instrument => instrument::Plan::read(&text).map(Said::Instrument),
        }
        .map_err(whole)
    }

    /// What may be written at the byte `caret` of `script`: what goes there first, then the rest, each
    /// by name.
    pub fn suggest(self, script: &str, caret: usize) -> Suggestions {
        let docs = &self.tongue().docs;
        let mut found = self.tongue().checker.lock().unwrap_or_else(PoisonError::into_inner).complete(script, caret);
        let typed = script[found.word.clone()].to_lowercase();
        let before = script[..found.word.start].trim_end();
        // What a member belongs to that is a table: Length in Length.Eighth.
        let table = before.strip_suffix('.').map(|b| &b[b.rfind(|c: char| !(c.is_alphanumeric() || c == '_')).map_or(0, |i| i + 1)..]);
        for s in found.list.iter_mut().filter(|s| s.kind == Kind::Member && s.owner.is_empty()) {
            s.owner = table.unwrap_or_default().to_string();
        }
        let options = found.list.iter().any(|s| s.kind == Kind::Option);
        let wanted: Vec<&str> = found.wanted.as_deref().map(|w| w.trim_end_matches('?').trim_matches(['(', ')']).split(" | ").collect()).unwrap_or_default();
        let fits = |s: &Suggestion| {
            let gives = |what: &str| {
                let end = s.of.rsplit("-> ").next().unwrap_or(&s.of);
                end == what || docs.tables.get(&s.name).is_some_and(|t| t == what)
            };
            // A note value is a length of time as well.
            wanted.iter().any(|w| gives(w) || *w == "Span" && gives("Length"))
        };
        let rank = |s: &Suggestion| -> u8 {
            let starts = s.name.to_lowercase().starts_with(&typed);
            let own = s.kind != Kind::Binding || docs.is_ours(&s.name) || !BESIDE.contains(&s.name.as_str());
            let first = s.kind == Kind::Option || s.kind == Kind::Binding && fits(s);
            // As it is written before what only reads alike: struck, not Struck.
            let alike = s.name.starts_with(&script[found.word.clone()]);
            !starts as u8 * 8 + !first as u8 * 4 + !own as u8 * 2 + !alike as u8
        };
        // Where options go nothing else does; and between a word's letters others are found too.
        found.list.retain(|s| (!options || s.kind == Kind::Option) && within(&typed, &s.name.to_lowercase()));
        // Without a letter typed, a place that wants something shows what fits.
        if typed.is_empty() && found.list.iter().any(|s| s.kind == Kind::Binding && fits(s)) {
            let kept: Vec<bool> = found.list.iter().map(|s| s.kind != Kind::Keyword && !BESIDE.contains(&s.name.as_str()) && fits(s)).collect();
            let mut kept = kept.into_iter();
            found.list.retain(|_| kept.next().unwrap_or(false));
        }
        let natural = |name: &str| (name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_').len(), name.to_string());
        if table == Some("Note") {
            // From the middle of the keyboard outwards.
            let far = |name: &str| KEYS.get(name).map_or(u8::MAX, |k| k.abs_diff(60));
            found.list.sort_by_key(|s| (rank(s), far(&s.name)));
        } else {
            found.list.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| natural(&a.name).1.cmp(&natural(&b.name).1)));
        }
        found
    }

    /// What the definitions say `name` of `owner` is, and how it is declared.
    pub fn about(self, owner: &str, name: &str) -> Option<(&'static str, &'static str)> {
        let (said, declared) = self.tongue().docs.of.get(&(owner.to_string(), name.to_string()))?;
        Some((said, declared))
    }

    /// How `s` is written.
    pub fn form(self, s: &Suggestion) -> Form {
        let declared = self.about(&s.owner, &s.name).map_or(s.of.as_str(), |(_, declared)| declared);
        let rest = declared.strip_prefix(s.name.as_str()).unwrap_or(declared).trim_start_matches([':', ' ']);
        // Past what it is of, where that is left open: mix<Kind>(…).
        let rest = rest.strip_prefix('<').and_then(|r| r.split_once('>')).map_or(rest, |(_, r)| r);
        let Some(takes) = rest.strip_prefix('(') else { return Form::Value };
        if takes.starts_with(')') {
            return Form::Called;
        }
        let first = takes.split_once(':').map_or("", |(_, of)| of.trim_start());
        if first.starts_with('{') || first.split([',', ')']).next().is_some_and(|of| of.ends_with("Options")) { Form::Options } else { Form::Taking }
    }

    /// What `s` is, or gives where it is called, in a word or two.
    pub fn gives(self, s: &Suggestion) -> &str {
        match (s.kind, self.about(&s.owner, &s.name)) {
            (Kind::Keyword, _) => "",
            // What it is given.
            (_, Some((_, declared))) if declared[s.name.len()..].starts_with('<') => "",
            (_, Some((_, declared))) => {
                let of = declared.rsplit_once(")").map_or(declared, |(_, after)| after);
                of.rsplit_once(": ").or(of.rsplit_once("-> ")).map_or("", |(_, of)| of)
            }
            _ if s.of.len() < 24 => &s.of,
            _ => "",
        }
    }

    /// What the word at the byte `at` of `script` is: its place, what it says and how it is declared.
    pub fn word_at(self, script: &str, at: usize) -> Option<(Range<usize>, &'static str, &'static str)> {
        let part = |c: char| c.is_alphanumeric() || c == '_';
        let start = script[..at].rfind(|c| !part(c)).map_or(0, |i| i + script[i..].chars().next().map_or(1, char::len_utf8));
        let end = script[at..].find(|c| !part(c)).map_or(script.len(), |i| at + i);
        let word = script.get(start..end).filter(|w| !w.is_empty())?;
        let found = self.suggest(script, end);
        let one = found.list.iter().find(|s| s.name == word)?;
        let (said, declared) = self.about(&one.owner, word)?;
        Some((start..end, said, declared))
    }
}

/// `problem` without what Luau says only to itself: how it came to it, a name of its own for one that
/// is missing, and all that is in a table something isn't in.
fn plainly(problem: Problem) -> Problem {
    let mut text = problem.text.rsplit("\ncaused by:").next().unwrap_or_default().trim().replace(['\n', '\t'], " ");
    if text.contains("%error-id%") {
        text = "A name is missing here".into();
    } else if let Some((key, _)) = text.split_once(" not found in table '{") {
        text = format!("{key} isn't in there");
    }
    Problem { text, ..problem }
}

/// What Luau comes with that a script hardly needs: at the end of what is suggested.
const BESIDE: [&str; 15] = ["assert", "error", "ipairs", "math", "next", "pairs", "rawequal", "rawget", "rawlen", "select", "table", "tonumber", "tostring", "type", "typeof"];

static KEYS: LazyLock<HashMap<String, u8>> = LazyLock::new(|| keys().collect());

/// Whether the letters of `typed` are in `name` in that order.
fn within(typed: &str, name: &str) -> bool {
    let mut rest = name.chars();
    typed.chars().all(|c| rest.any(|n| n == c))
}

/// What the definitions say of what is in them.
struct Docs {
    /// By what it is in (nothing, for what stands alone) and its name: what it says, and how it is
    /// declared.
    of: HashMap<(String, String), (String, String)>,
    /// The tables of values of one type, and that type: Length, of Lengths.
    tables: HashMap<String, String>,
}

impl Docs {
    fn of(definitions: &str) -> Self {
        let mut docs = Docs { of: HashMap::new(), tables: HashMap::new() };
        let (mut said, mut within) = (String::new(), None::<String>);
        let word = |text: &str| text.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>();
        for line in definitions.lines() {
            let line = line.trim();
            if let Some(text) = line.strip_prefix("--- ") {
                said = if said.is_empty() { text.to_string() } else { format!("{said} {text}") };
                continue;
            }
            let said = std::mem::take(&mut said);
            if matches!(line, "end" | "}") {
                within = None;
            } else if let Some(owner) = &within {
                let member = line.strip_prefix("function ").unwrap_or(line);
                let name = word(member);
                // What a sign does isn't asked for by a name.
                if name.starts_with("__") {
                    continue;
                }
                if let Some((_, of)) = line.trim_end_matches(',').split_once(": ").filter(|_| !line.starts_with("function")) {
                    docs.tables.entry(owner.clone()).or_insert_with(|| of.to_string());
                }
                // The object itself is before the colon where it is called.
                let declared = member.trim_end_matches(',').replacen("self, ", "", 1).replacen("self", "", 1);
                docs.of.insert((owner.clone(), name), (said, declared));
            } else if let Some(rest) = line.strip_prefix("declare extern type ").or(line.strip_prefix("type ")) {
                within = (line.ends_with("with") || line.ends_with('{')).then(|| word(rest));
            } else if let Some(rest) = line.strip_prefix("declare ") {
                let rest = rest.strip_prefix("function ").unwrap_or(rest);
                within = line.ends_with('{').then(|| word(rest));
                let declared = if within.is_some() { word(rest) } else { rest.to_string() };
                docs.of.insert((String::new(), word(rest)), (said, declared));
            }
        }
        docs
    }

    fn is_ours(&self, name: &str) -> bool {
        self.of.contains_key(&(String::new(), name.to_string()))
    }
}

/// How something is written: as it is, or called with nothing, with something, or with options in
/// braces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Form {
    Value,
    Called,
    Taking,
    Options,
}

#[cfg(test)]
mod tests;
