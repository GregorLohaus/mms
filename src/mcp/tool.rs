//! What a tool is: its name, what it does, what it takes and the code that does it, in one place.
//! What an agent is told of it (its description and JSON schema), the check of what the agent passes,
//! and its part of the README are all made from that, so none of them can say anything else.
//!
//! A tool holds the actions that are about one thing, as agents do worse the more tools there are to
//! pick from: `clips` adds, slices and joins, by the `action` it is called with. A tool of one action
//! is called without.

use std::fmt::Write;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

pub struct Tool<R: 'static> {
    pub name: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    /// It reaches others than this computer.
    pub open: bool,
    pub actions: &'static [Action<R>],
}

pub struct Action<R: 'static> {
    /// Empty in a tool of one action.
    pub name: &'static str,
    /// What it does, and what it gives.
    pub about: &'static str,
    pub takes: &'static [Param],
    pub effect: Effect,
    pub run: R,
}

/// What is different afterwards.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    /// Nothing.
    Reads,
    /// Something, that can be had back.
    Changes,
    /// What Undo doesn't bring back may be gone: a file, a project that wasn't saved.
    Loses,
}

#[derive(Clone, Copy)]
pub struct Param {
    pub name: &'static str,
    pub about: &'static str,
    pub kind: Kind,
    pub needed: bool,
    /// It is kept out of reports: a password, what is typed.
    pub secret: bool,
}

#[derive(Clone, Copy)]
pub enum Kind {
    Flag,
    Text,
    /// A number mms calls something by.
    Id,
    Whole { least: i64, most: i64 },
    Number { least: f64, most: f64, unit: &'static str },
    /// One of these words.
    Choice(fn() -> Vec<&'static str>),
    List(&'static Kind),
    /// So many numbers, called these.
    Numbers(&'static [&'static str]),
    /// Several values, each by its name.
    Fields(&'static [Param]),
}

impl Kind {
    /// A number of any size.
    pub const fn any(unit: &'static str) -> Self {
        Self::Number { least: f64::NEG_INFINITY, most: f64::INFINITY, unit }
    }

    /// Any from zero on.
    pub const fn from_zero(unit: &'static str) -> Self {
        Self::Number { least: 0.0, most: f64::INFINITY, unit }
    }

    pub const fn within(least: f64, most: f64) -> Self {
        Self::Number { least, most, unit: "" }
    }

    pub const fn count(least: i64, most: i64) -> Self {
        Self::Whole { least, most }
    }

    /// An index, from zero.
    pub const INDEX: Self = Self::count(0, i64::MAX);

    pub fn schema(&self) -> Value {
        match *self {
            Self::Flag => json!({ "type": "boolean" }),
            Self::Text => json!({ "type": "string" }),
            Self::Id => json!({ "type": "integer", "minimum": 0 }),
            Self::Whole { least, most } => {
                let mut schema = json!({ "type": "integer" });
                if least > i64::MIN {
                    schema["minimum"] = least.into();
                }
                if most < i64::MAX {
                    schema["maximum"] = most.into();
                }
                schema
            }
            Self::Number { least, most, .. } => {
                let mut schema = json!({ "type": "number" });
                if least.is_finite() {
                    schema["minimum"] = least.into();
                }
                if most.is_finite() {
                    schema["maximum"] = most.into();
                }
                schema
            }
            Self::Choice(words) => json!({ "type": "string", "enum": words() }),
            Self::List(of) => json!({ "type": "array", "items": of.schema(), "minItems": 1 }),
            Self::Numbers(names) => json!({ "type": "array", "items": { "type": "number" }, "minItems": names.len(), "maxItems": names.len() }),
            Self::Fields(fields) => {
                let needed: Vec<&str> = fields.iter().filter(|f| f.needed).map(|f| f.name).collect();
                json!({
                    "type": "object",
                    "properties": fields.iter().map(|f| (f.name.to_string(), f.schema())).collect::<Map<_, _>>(),
                    "required": needed,
                    "additionalProperties": false,
                })
            }
        }
    }

    /// What each of its values has, by name.
    #[cfg(test)]
    fn fields(&self) -> &'static [Param] {
        match self {
            Self::Fields(fields) => fields,
            Self::List(of) => of.fields(),
            _ => &[],
        }
    }

    /// What is wrong with `value`, as the rest of a sentence that starts with its name.
    fn check(&self, value: &Value) -> Result<(), String> {
        let range = |low: bool, high: bool, least: &dyn std::fmt::Display, most: &dyn std::fmt::Display, unit: &str| {
            let unit = if unit.is_empty() { String::new() } else { format!(" {unit}") };
            Err(match (low, high) {
                (true, true) => format!("is from {least} to {most}{unit}, not {value}"),
                (true, false) => format!("is {least}{unit} or more, not {value}"),
                _ => format!("is {most}{unit} at most, not {value}"),
            })
        };
        match *self {
            Self::Flag => value.is_boolean().then_some(()).ok_or_else(|| format!("is true or false, not {value}")),
            Self::Text => value.is_string().then_some(()).ok_or_else(|| format!("is text, not {value}")),
            Self::Id => value.as_u64().map(|_| ()).ok_or_else(|| format!("is an id, a whole number, not {value}")),
            Self::Whole { least, most } => match value.as_i64() {
                None => Err(format!("is a whole number, not {value}")),
                Some(n) if n < least || n > most => range(least > i64::MIN, most < i64::MAX, &least, &most, ""),
                Some(_) => Ok(()),
            },
            Self::Number { least, most, unit } => match value.as_f64() {
                None => Err(format!("is a number, not {value}")),
                Some(n) if n < least || n > most => range(least.is_finite(), most.is_finite(), &least, &most, unit),
                Some(_) => Ok(()),
            },
            Self::Choice(words) => {
                let words = words();
                match value.as_str() {
                    Some(word) if words.contains(&word) => Ok(()),
                    _ => Err(format!("is one of {}, not {value}", words.join(", "))),
                }
            }
            Self::List(of) => {
                let items = value.as_array().filter(|items| !items.is_empty()).ok_or_else(|| format!("is a list with something in it, not {value}"))?;
                items.iter().enumerate().try_for_each(|(i, item)| of.check(item).map_err(|e| format!("has a wrong item {i}, which {e}")))
            }
            Self::Numbers(names) => {
                let right = value.as_array().is_some_and(|v| v.len() == names.len() && v.iter().all(Value::is_number));
                right.then_some(()).ok_or_else(|| format!("is the {} numbers [{}], not {value}", names.len(), names.join(", ")))
            }
            Self::Fields(fields) => {
                let object = value.as_object().ok_or_else(|| format!("is an object, not {value}"))?;
                check_all(fields, object).map_err(|e| format!("isn't right: {e}"))
            }
        }
    }

    /// Writes 4.0 as 4 where a whole number is meant: JSON has them the same.
    fn tidy(&self, value: &mut Value) {
        match (self, value) {
            (Self::Id | Self::Whole { .. }, value) => {
                if let Some(whole) = value.as_f64().filter(|n| value.is_f64() && n.fract() == 0.0 && n.abs() < 1e15) {
                    *value = (whole as i64).into();
                }
            }
            (Self::List(of), Value::Array(items)) => items.iter_mut().for_each(|item| of.tidy(item)),
            _ => {}
        }
    }

    fn unit(&self) -> &'static str {
        match self {
            Self::Number { unit, .. } => unit,
            Self::List(of) => of.unit(),
            _ => "",
        }
    }
}

/// Whether `given` has all that is needed of `takes`, each as it should be, and nothing else.
fn check_all(takes: &[Param], given: &Map<String, Value>) -> Result<(), String> {
    if let Some(other) = given.keys().find(|k| !takes.iter().any(|p| p.name == *k)) {
        let known: Vec<&str> = takes.iter().map(|p| p.name).collect();
        return Err(format!("there is no `{other}` here; {}", if known.is_empty() { "it takes nothing".into() } else { format!("it takes {}", known.join(", ")) }));
    }
    for param in takes {
        match given.get(param.name) {
            Some(value) => param.kind.check(value).map_err(|e| format!("`{}` {e}", param.name))?,
            None if param.needed => return Err(format!("`{}` is missing: {}", param.name, param.about)),
            None => {}
        }
    }
    Ok(())
}

impl Param {
    pub const fn new(name: &'static str, kind: Kind, about: &'static str) -> Self {
        Self { name, about, kind, needed: false, secret: false }
    }

    pub const fn needed(self) -> Self {
        Self { needed: true, ..self }
    }

    pub const fn secret(self) -> Self {
        Self { secret: true, ..self }
    }

    /// What it is, with its unit.
    fn told(&self) -> String {
        match self.kind.unit() {
            "" => self.about.into(),
            unit => format!("{} (in {unit})", self.about),
        }
    }

    fn schema(&self) -> Value {
        let mut schema = self.kind.schema();
        schema["description"] = self.told().into();
        schema
    }
}

/// What a tool was called with, checked: all that is needed is there, and as it should be.
pub struct Args(Map<String, Value>);

impl Args {
    pub fn raw(&self, name: &str) -> Option<&Value> {
        self.0.get(name)
    }

    pub fn get<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        self.0.get(name).and_then(|v| T::deserialize(v).ok())
    }

    /// One that the action needs.
    pub fn need<T: DeserializeOwned>(&self, name: &str) -> Result<T, String> {
        let value = self.0.get(name).ok_or_else(|| format!("`{name}` is missing"))?;
        T::deserialize(value).map_err(|e| format!("`{name}`: {e}"))
    }

    pub fn on(&self, name: &str) -> bool {
        self.get(name).unwrap_or(false)
    }
}

/// What a tool gives: an object, and a picture for what is to be looked at.
#[derive(Debug, Default)]
pub struct Answer {
    pub value: Value,
    /// As PNG.
    pub picture: Option<Vec<u8>>,
}

impl From<Value> for Answer {
    fn from(value: Value) -> Self {
        Self { value, picture: None }
    }
}

/// `name` with what it takes, what may be left out in brackets.
fn usage(name: &str, takes: &[Param]) -> String {
    let takes = takes.iter().map(|p| if p.needed { p.name.to_string() } else { format!("[{}]", p.name) });
    std::iter::once(name.to_string()).filter(|n| !n.is_empty()).chain(takes).collect::<Vec<_>>().join(" ")
}

impl<R> Tool<R> {
    /// Its one action, if it isn't told which.
    fn only(&self) -> Option<&Action<R>> {
        self.actions.first().filter(|a| a.name.is_empty())
    }

    pub fn reads_only(&self) -> bool {
        self.actions.iter().all(|a| a.effect == Effect::Reads)
    }

    pub fn may_lose(&self) -> bool {
        self.actions.iter().any(|a| a.effect == Effect::Loses)
    }

    pub fn description(&self) -> String {
        let mut text = self.about.to_string();
        match self.only() {
            Some(only) => text = [text.as_str(), only.about].join(" ").trim().to_string(),
            None => {
                text += "\nActions, with what each takes ([] may be left out):";
                for action in self.actions {
                    let _ = write!(text, "\n- {}: {}", usage(action.name, action.takes), action.about);
                }
            }
        }
        text
    }

    /// All that its actions take, each once: its name, its schema and what it is. Where it is
    /// described otherwise in some of the actions, that says in which, and where it may be less or
    /// more in some, the schema leaves that to their check.
    fn params(&self) -> Vec<(&'static str, Value, String)> {
        let mut names: Vec<&'static str> = Vec::new();
        for param in self.actions.iter().flat_map(|a| a.takes) {
            if !names.contains(&param.name) {
                names.push(param.name);
            }
        }
        let merged = |name: &'static str| {
            let mut schema = Value::Null;
            let mut texts: Vec<(String, Vec<&str>)> = Vec::new();
            for (action, param) in self.actions.iter().filter_map(|a| Some((a.name, a.takes.iter().find(|p| p.name == name)?))) {
                let (told, kind) = (param.told(), param.kind.schema());
                match texts.iter_mut().find(|(text, _)| *text == told) {
                    Some((_, actions)) => actions.push(action),
                    None => texts.push((told, vec![action])),
                }
                match schema.as_object_mut() {
                    None => schema = kind,
                    Some(schema) => schema.retain(|k, v| !["minimum", "maximum"].contains(&k.as_str()) || kind.get(k) == Some(v)),
                }
            }
            let told = match texts.as_slice() {
                [(text, _)] => text.clone(),
                texts => texts.iter().map(|(text, actions)| format!("For {}: {text}", actions.join(", "))).collect::<Vec<_>>().join(". "),
            };
            (name, schema, told)
        };
        names.into_iter().map(merged).collect()
    }

    /// One flat object, as some models are given no schema that chooses between several.
    pub fn schema(&self) -> Map<String, Value> {
        let mut properties = Map::new();
        let mut needed = Vec::new();
        if self.only().is_none() {
            let names: Vec<&str> = self.actions.iter().map(|a| a.name).collect();
            properties.insert("action".into(), json!({ "type": "string", "enum": names, "description": "What to do" }));
            needed.push("action");
        }
        for (name, mut schema, told) in self.params() {
            schema["description"] = told.into();
            properties.insert(name.into(), schema);
            if self.actions.iter().all(|a| a.takes.iter().any(|p| p.name == name && p.needed)) {
                needed.push(name);
            }
        }
        let schema = json!({ "type": "object", "properties": properties, "required": needed, "additionalProperties": false });
        let Value::Object(schema) = schema else { unreachable!() };
        schema
    }

    /// Which action `given` is for, and what is for it. What an agent passed as null it left out.
    pub fn check(&self, given: Map<String, Value>) -> Result<(&Action<R>, Args), String> {
        let mut given: Map<String, Value> = given.into_iter().filter(|(_, v)| !v.is_null()).collect();
        let action = match self.only() {
            Some(only) => only,
            None => {
                let names = || self.actions.iter().map(|a| a.name).collect::<Vec<_>>().join(", ");
                let name = given.remove("action").ok_or_else(|| format!("`action` is missing: one of {}", names()))?;
                self.actions.iter().find(|a| Some(a.name) == name.as_str()).ok_or_else(|| format!("{} has no action {name}: it has {}", self.name, names()))?
            }
        };
        for param in action.takes {
            if let Some(value) = given.get_mut(param.name) {
                param.kind.tidy(value);
            }
        }
        check_all(action.takes, &given).map_err(|e| {
            let what = [self.name, action.name].join(" ");
            format!("{}: {e}", what.trim())
        })?;
        Ok((action, Args(given)))
    }
}

/// A call as a report tells it, on one line and without what is to stay out of it.
pub fn noted<R>(tool: &Tool<R>, action: &Action<R>, args: &Args) -> String {
    let shown = |p: &&Param| args.raw(p.name).map(|v| if p.secret { format!("{}=(not kept)", p.name) } else { format!("{}={v}", p.name) });
    let words = [tool.name, action.name].into_iter().filter(|w| !w.is_empty()).map(String::from);
    words.chain(action.takes.iter().filter_map(|p| shown(&p))).collect::<Vec<_>>().join(" ")
}

/// The tools as the README lists them.
#[cfg(test)]
pub fn readme<R>(tools: &[&Tool<R>]) -> String {
    let cell = |text: &str| text.replace('|', "\\|").replace('\n', " ");
    let mut out = String::new();
    for tool in tools {
        let _ = write!(out, "### `{}`\n\n{}\n\n", tool.name, tool.about);
        if let Some(only) = tool.only() {
            if !only.about.is_empty() {
                let _ = write!(out, "{}\n\n", only.about);
            }
        } else {
            let _ = writeln!(out, "| Action | What it does |\n| --- | --- |");
            for action in tool.actions {
                let _ = writeln!(out, "| `{}` | {} |", usage(action.name, action.takes), cell(action.about));
            }
            out.push('\n');
        }
        let params = tool.params();
        if !params.is_empty() {
            for (name, _, told) in params {
                let fields = tool.actions.iter().flat_map(|a| a.takes).find(|p| p.name == name).map_or(&[][..], |p| p.kind.fields());
                let each = if fields.is_empty() { String::new() } else { format!(": `{}` each", usage("", fields)) };
                let _ = writeln!(out, "- `{name}`: {told}{each}");
            }
            out.push('\n');
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIP: Param = Param::new("clip", Kind::Id, "A clip's id").needed();
    const AT: Param = Param::new("at", Kind::from_zero("beats"), "Where");

    static CLIPS: Tool<u8> = Tool {
        name: "clips",
        title: "Clips",
        about: "Works on clips.",
        open: false,
        actions: &[
            Action { name: "cut", about: "cuts one", takes: &[CLIP, AT.needed(), Param::new("sliced", Kind::Flag, "In slices")], effect: Effect::Changes, run: 1 },
            Action {
                name: "make",
                about: "makes one",
                takes: &[
                    Param { about: "Where to", kind: Kind::any("beats"), ..AT },
                    Param::new("kind", Kind::Choice(|| vec!["midi", "audio"]), "Which"),
                    Param::new("level", Kind::Number { least: -60.0, most: 6.0, unit: "dB" }, "How loud"),
                    Param::new("notes", Kind::List(&Kind::Fields(&[Param::new("pitch", Kind::count(0, 127), "Which").needed()])), "What is in it"),
                    Param::new("word", Kind::Text, "To get in").secret(),
                ],
                effect: Effect::Loses,
                run: 2,
            },
        ],
    };
    static LOOK: Tool<u8> = Tool { name: "look", title: "Look", about: "Looks.", open: false, actions: &[Action { name: "", about: "", takes: &[AT], effect: Effect::Reads, run: 3 }] };

    fn check(given: Value) -> Result<(u8, Args), String> {
        let Value::Object(given) = given else { unreachable!() };
        CLIPS.check(given).map(|(action, args)| (action.run, args))
    }

    #[test]
    fn a_call_is_checked_before_it_is_run() {
        let (run, args) = check(json!({ "action": "cut", "clip": 4.0, "at": 2, "sliced": null })).unwrap();
        assert_eq!((run, args.need("clip"), args.need("at")), (1, Ok(4u64), Ok(2.0)));
        assert!(!args.on("sliced") && args.raw("sliced").is_none());

        let wrong = |given: Value| check(given).map(|_| ()).unwrap_err();
        assert_eq!(wrong(json!({})), "`action` is missing: one of cut, make");
        assert_eq!(wrong(json!({ "action": "paste" })), "clips has no action \"paste\": it has cut, make");
        assert_eq!(wrong(json!({ "action": "cut", "at": 1 })), "clips cut: `clip` is missing: A clip's id");
        assert_eq!(wrong(json!({ "action": "cut", "clip": 1, "at": 1, "kind": "midi" })), "clips cut: there is no `kind` here; it takes clip, at, sliced");
        assert_eq!(wrong(json!({ "action": "cut", "clip": -1, "at": 1 })), "clips cut: `clip` is an id, a whole number, not -1");
        assert_eq!(wrong(json!({ "action": "cut", "clip": 1, "at": -0.5 })), "clips cut: `at` is 0 beats or more, not -0.5");
        assert_eq!(wrong(json!({ "action": "cut", "clip": 1, "at": "2" })), "clips cut: `at` is a number, not \"2\"");
        assert_eq!(wrong(json!({ "action": "make", "level": 7 })), "clips make: `level` is from -60 to 6 dB, not 7");
        assert_eq!(wrong(json!({ "action": "make", "kind": "MIDI" })), "clips make: `kind` is one of midi, audio, not \"MIDI\"");
        assert_eq!(wrong(json!({ "action": "make", "notes": [{ "pitch": 60 }, { "pitch": 200 }] })), "clips make: `notes` has a wrong item 1, which isn't right: `pitch` is from 0 to 127, not 200");
    }

    #[test]
    fn the_schema_and_the_hints_come_from_the_actions() {
        let schema = Value::Object(CLIPS.schema());
        assert_eq!(schema["properties"]["action"]["enum"], json!(["cut", "make"]));
        assert_eq!(schema["required"], json!(["action"]), "clip is needed by one of them only");
        assert_eq!(schema["properties"]["level"], json!({ "type": "number", "minimum": -60.0, "maximum": 6.0, "description": "How loud (in dB)" }));
        assert_eq!(schema["properties"]["at"], json!({ "type": "number", "description": "For cut: Where (in beats). For make: Where to (in beats)" }), "make takes one below 0");
        assert_eq!(schema["properties"]["notes"]["items"]["required"], json!(["pitch"]));
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(CLIPS.description(), "Works on clips.\nActions, with what each takes ([] may be left out):\n- cut clip at [sliced]: cuts one\n- make [at] [kind] [level] [notes] [word]: makes one");
        assert!(!CLIPS.reads_only() && CLIPS.may_lose());

        assert!(LOOK.reads_only() && !LOOK.may_lose());
        assert_eq!(LOOK.description(), "Looks.");
        assert_eq!(Value::Object(LOOK.schema())["properties"], json!({ "at": { "type": "number", "minimum": 0.0, "description": "Where (in beats)" } }));
        assert_eq!(LOOK.check(Map::new()).unwrap().0.run, 3);
    }

    #[test]
    fn a_report_tells_a_call_without_its_secrets() {
        let (_, args) = check(json!({ "action": "make", "kind": "midi", "word": "sesame" })).unwrap();
        assert_eq!(noted(&CLIPS, &CLIPS.actions[1], &args), "clips make kind=\"midi\" word=(not kept)");
    }
}
