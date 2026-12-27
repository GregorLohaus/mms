//! Scripts: what a Script device plays, written in Luau (Lua with types). A script runs once, when it
//! is changed, and never while notes play: what it calls only notes down what is to happen, and what
//! comes of it, a `Plan`, is what the audio thread plays. So a script can't be too slow, nor play
//! otherwise in a render than live.
//!
//! What it may use is declared in `definitions.luau`, which it is checked against and suggestions
//! come from, and done in `prelude.luau`. A script says things by name (`Note.C3`,
//! `Length.Eighth`), so that everything it can say is suggested and what isn't there is underlined; text
//! is only for the names of knobs.

pub mod plan;

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

pub use luau::{Kind, Problem, Suggestion, Suggestions};
pub use plan::Plan;

use crate::model::scale::ScaleKind;

/// What a Script device is new: notes go through it as they are.
pub const STARTER: &str = "-- Notes go through as they are. Type a colon after input to see what can be done to them.\nreturn input\n";

/// The most a script is, in bytes.
pub const LONGEST: usize = 64 << 10;

/// How a script is written, for one who reads it before `DEFINITIONS`: an agent.
pub const GUIDE: &str = include_str!("guide.md");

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

/// All a script may use, as it is declared: `definitions.luau`, the keys and the scales.
pub static DEFINITIONS: LazyLock<String> = LazyLock::new(|| {
    let mut text = include_str!("definitions.luau").to_string();
    text.push_str("\n--- The keys of the keyboard, C3 in its middle: Cs3 and Db3 are the black key over it, C_1 is C-1.\ndeclare Note: {\n");
    keys().for_each(|(name, _)| text.push_str(&format!("    {name}: Pitch,\n")));
    text.push_str("}\n\n--- The scales.\ndeclare Scale: {\n");
    ScaleKind::ALL.into_iter().for_each(|kind| text.push_str(&format!("    {}: ScaleKind,\n", scale_name(kind))));
    text.push_str("}\n");
    text
});

static PRELUDE: LazyLock<String> = LazyLock::new(|| {
    let keys: Vec<String> = keys().map(|(name, key)| format!("{name}={key}")).collect();
    let scales: Vec<String> = ScaleKind::ALL.into_iter().map(|kind| format!("{}={{{}}}", scale_name(kind), kind.intervals().iter().map(u8::to_string).collect::<Vec<_>>().join(","))).collect();
    // On its first line, so that the lines after it stay what they are in the file.
    format!("local NOTES, SCALES = {{{}}}, {{{}}} {}", keys.join(","), scales.join(","), include_str!("prelude.luau"))
});

static CHECKER: LazyLock<Mutex<luau::Checker>> = LazyLock::new(|| Mutex::new(luau::Checker::new(&DEFINITIONS).unwrap_or_else(|wrong| panic!("definitions.luau: {wrong:?}"))));

/// What came of a script: what it plays, or all that is wrong in it.
pub type Made = Result<Plan, Vec<Problem>>;

/// What came of the scripts met lately: a project's are asked for again each time it changes.
static MADE: LazyLock<Mutex<HashMap<Arc<str>, Arc<Made>>>> = LazyLock::new(Default::default);
const KEPT: usize = 256;

/// Checks and runs `script`.
pub fn make(script: &Arc<str>) -> Arc<Made> {
    if let Some(made) = MADE.lock().unwrap_or_else(PoisonError::into_inner).get(script) {
        return made.clone();
    }
    let made = Arc::new(work_out(script));
    let mut all = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    if all.len() >= KEPT {
        all.clear();
    }
    all.insert(script.clone(), made.clone());
    made
}

fn work_out(script: &str) -> Made {
    let whole = |text: String| vec![Problem { at: 0..0, line: 1, text }];
    if script.len() > LONGEST {
        return Err(whole(format!("A script is {} KB at the most", LONGEST >> 10)));
    }
    let wrong = CHECKER.lock().unwrap_or_else(PoisonError::into_inner).check(script);
    if !wrong.is_empty() {
        return Err(wrong.into_iter().map(plainly).collect());
    }
    let text = luau::run(&PRELUDE, script).map_err(|p| vec![p])?;
    Plan::read(&text).map_err(whole)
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

/// What may be written at the byte `caret` of `script`: what goes there first, then the rest, each
/// by name.
pub fn suggest(script: &str, caret: usize) -> Suggestions {
    let mut found = CHECKER.lock().unwrap_or_else(PoisonError::into_inner).complete(script, caret);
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
            end == what || DOCS.tables.get(&s.name).is_some_and(|t| t == what)
        };
        // A note value is a length of time as well.
        wanted.iter().any(|w| gives(w) || *w == "Span" && gives("Length"))
    };
    let rank = |s: &Suggestion| -> u8 {
        let starts = s.name.to_lowercase().starts_with(&typed);
        let own = s.kind != Kind::Binding || DOCS.is_ours(&s.name) || !BESIDE.contains(&s.name.as_str());
        let first = s.kind == Kind::Option || s.kind == Kind::Binding && fits(s);
        !starts as u8 * 4 + !first as u8 * 2 + !own as u8
    };
    // Where options go nothing else does; and between a word's letters others are found too.
    found.list.retain(|s| (!options || s.kind == Kind::Option) && within(&typed, &s.name.to_lowercase()));
    // Without a letter typed, a place that wants something shows what fits.
    if typed.is_empty() && found.list.iter().any(|s| s.kind == Kind::Binding && fits(s)) {
        let kept: Vec<bool> = found.list.iter().map(|s| s.kind != Kind::Keyword && fits(s)).collect();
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
    fn is_ours(&self, name: &str) -> bool {
        self.of.contains_key(&(String::new(), name.to_string()))
    }
}

static DOCS: LazyLock<Docs> = LazyLock::new(|| {
    let mut docs = Docs { of: HashMap::new(), tables: HashMap::new() };
    let (mut said, mut within) = (String::new(), None::<String>);
    let word = |text: &str| text.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>();
    for line in DEFINITIONS.lines() {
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
});

/// What the definitions say `name` of `owner` is, and how it is declared.
pub fn about(owner: &str, name: &str) -> Option<(&'static str, &'static str)> {
    let (said, declared) = DOCS.of.get(&(owner.to_string(), name.to_string()))?;
    Some((said, declared))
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

/// How `s` is written.
pub fn form(s: &Suggestion) -> Form {
    let declared = about(&s.owner, &s.name).map_or(s.of.as_str(), |(_, declared)| declared);
    let rest = declared.strip_prefix(s.name.as_str()).unwrap_or(declared).trim_start_matches([':', ' ']);
    let Some(takes) = rest.strip_prefix('(') else { return Form::Value };
    if takes.starts_with(')') {
        return Form::Called;
    }
    let first = takes.split_once(':').map_or("", |(_, of)| of.trim_start());
    if first.starts_with('{') || first.split([',', ')']).next().is_some_and(|of| of.ends_with("Options")) { Form::Options } else { Form::Taking }
}

/// What `s` is, or gives where it is called, in a word or two.
pub fn gives(s: &Suggestion) -> &str {
    match (s.kind, about(&s.owner, &s.name)) {
        (Kind::Keyword, _) => "",
        (_, Some((_, declared))) => {
            let of = declared.rsplit_once(")").map_or(declared, |(_, after)| after);
            of.rsplit_once(": ").or(of.rsplit_once("-> ")).map_or("", |(_, of)| of)
        }
        _ if s.of.len() < 24 => &s.of,
        _ => "",
    }
}

/// What the word at the byte `at` of `script` is: its place, what it says and how it is declared.
pub fn word_at(script: &str, at: usize) -> Option<(Range<usize>, &'static str, &'static str)> {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let start = script[..at].rfind(|c| !part(c)).map_or(0, |i| i + script[i..].chars().next().map_or(1, char::len_utf8));
    let end = script[at..].find(|c| !part(c)).map_or(script.len(), |i| at + i);
    let word = script.get(start..end).filter(|w| !w.is_empty())?;
    let found = suggest(script, end);
    let one = found.list.iter().find(|s| s.name == word)?;
    let (said, declared) = about(&one.owner, word)?;
    Some((start..end, said, declared))
}

#[cfg(test)]
mod tests;
