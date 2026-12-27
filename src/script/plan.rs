//! What a script says, as the device plays it: the knobs it has and the parts its notes go through,
//! each after those it takes its notes from. Read from what `prelude.luau` writes; everything the
//! audio thread needs is worked out here.

use serde::Deserialize;
use serde_json::Value as Json;

use crate::audio::draw::Draw;
use crate::model::{Bars, Param, arp, scale};

/// The most parts a script has, and the most of what a number is reckoned with.
pub const MOST_PARTS: usize = 64;
const MOST_OPS: usize = 256;
/// How deep a number is nested, which is how many are kept while it is reckoned.
const DEEP: usize = 24;
/// How many steps a generator's picks go on for before they come again.
const PICKS: usize = 1 << 14;
/// The scale of a song without one, for notes made up from it: C major.
const WHITE_KEYS: u16 = 0b1010_1011_0101;
/// The velocity of a note where nothing says it.
pub const PLAIN: f64 = 0.8;

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Plan {
    pub knobs: Vec<Knob>,
    pub nodes: Vec<Node>,
    /// The part whose notes come out.
    pub plays: usize,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Knob {
    name: String,
    #[serde(default)]
    switch: bool,
    default: f32,
    #[serde(default)]
    min: f32,
    #[serde(default)]
    max: f32,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    whole: bool,
}

impl Knob {
    /// The parameter it is on the device.
    pub fn param(&self) -> Param {
        if self.switch {
            return Param::choice(&self.name, &["Off", "On"], self.default as usize);
        }
        let unit = match self.unit.as_str() {
            "Percent" => "%",
            "Milliseconds" => "ms",
            "Semitones" => "st",
            _ => "",
        };
        let new = if self.whole { Param::whole } else { Param::new };
        new(&self.name, self.min, self.max, self.default, unit)
    }
}

/// A length of time in beats and bars; where it is a note value, which one and how it is played, as
/// `model::note_value` takes them.
#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
pub struct Span {
    beats: f64,
    bars: f64,
    #[serde(default)]
    pub index: usize,
    #[serde(default)]
    pub feel: usize,
}

impl Span {
    /// The shortest there is, in beats: what is over sooner would be a sound of its own.
    const LEAST: f64 = 1.0 / 64.0;

    /// How many beats it is at `place`.
    pub fn beats(&self, bars: &Bars, place: f64) -> f64 {
        (self.beats + if self.bars > 0.0 { self.bars * bars.beats_per_bar(place) } else { 0.0 }).max(Self::LEAST)
    }

    /// Where the one that `place` is in starts, and how long it is: they follow one another from the
    /// song's start, bars from where their section starts.
    pub fn around(&self, bars: &Bars, place: f64) -> (f64, f64) {
        if self.bars >= 1.0 && self.bars.fract() == 0.0 {
            let (start, end) = bars.group_at(place, self.bars as i64);
            return (start, end - start);
        }
        let origin = if self.bars > 0.0 { bars.bar_at(place).1 } else { 0.0 };
        let long = self.beats(bars, place);
        (origin + ((place - origin) / long + 1e-9).floor() * long, long)
    }
}

/// Where and for what a number is reckoned.
#[derive(Clone, Copy)]
pub struct At<'a> {
    pub knobs: &'a [f32],
    pub bars: &'a Bars,
    /// Where in the song, as it is written.
    pub place: f64,
    /// Where what is drawn is drawn from: the place, or for what repeats that in its first pass.
    pub drawn: f64,
    pub pitch: u8,
    pub velocity: f64,
    pub draw: Draw,
}

#[derive(Clone, PartialEq, Debug)]
enum Op {
    Number(f64),
    Knob(usize),
    Velocity,
    Pitch,
    Beat,
    Bar,
    Plus,
    Minus,
    Times,
    Above,
    Either,
    Not,
    Draw(u32),
    /// How far through it is, from 0 to 1.
    Phase(Span),
    Wave(Wave, Span),
    Sequence(Vec<f64>, Span),
    InBar(i64, i64),
    OnGrid(Span),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Wave {
    Sine,
    Triangle,
    Square,
}

/// How near to a line of a grid a note is on it, in beats.
const NEAR: f64 = 1.0 / 48.0;

/// A number that may move, or a condition (1 where it is so, else 0): what it is reckoned with, in
/// the order it is.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(try_from = "Json")]
pub struct Value(Vec<Op>);

impl TryFrom<Json> for Value {
    type Error = String;

    fn try_from(json: Json) -> Result<Self, String> {
        let mut ops = Vec::new();
        reckon(&json, &mut ops, 0)?;
        Ok(Self(ops))
    }
}

fn reckon(json: &Json, ops: &mut Vec<Op>, deep: usize) -> Result<(), String> {
    if deep >= DEEP || ops.len() >= MOST_OPS {
        return Err("A number is made of too much".into());
    }
    if let Some(n) = json.as_f64() {
        ops.push(Op::Number(n));
        return Ok(());
    }
    let part = |key: &str| json.get(key).ok_or_else(|| format!("no {key} in a number"));
    let span = |key: &str| serde_json::from_value::<Span>(part(key)?.clone()).map_err(|e| e.to_string());
    let count = |key: &str| part(key)?.as_f64().map(|n| n as i64).ok_or_else(|| format!("{key} is no number"));
    let op = part("op")?.as_str().unwrap_or_default();
    let two = |op: Op, ops: &mut Vec<Op>| {
        reckon(part("a")?, ops, deep + 1)?;
        reckon(part("b")?, ops, deep + 1)?;
        ops.push(op);
        Ok(())
    };
    let op = match op {
        "plus" => return two(Op::Plus, ops),
        "minus" => return two(Op::Minus, ops),
        "times" => return two(Op::Times, ops),
        "above" => return two(Op::Above, ops),
        "either" => return two(Op::Either, ops),
        "not" => {
            reckon(part("a")?, ops, deep + 1)?;
            Op::Not
        }
        "knob" => Op::Knob(count("a")? as usize),
        "velocity" => Op::Velocity,
        "pitch" => Op::Pitch,
        "beat" => Op::Beat,
        "bar" => Op::Bar,
        "draw" => Op::Draw(count("a")? as u32),
        "phase" => Op::Phase(span("a")?),
        "wave" => {
            let shape = match part("shape")?.as_str() {
                Some("Triangle") => Wave::Triangle,
                Some("Square") => Wave::Square,
                _ => Wave::Sine,
            };
            Op::Wave(shape, span("a")?)
        }
        "sequence" => Op::Sequence(part("b")?.as_array().ok_or("a sequence has values")?.iter().filter_map(Json::as_f64).collect(), span("a")?),
        "in_bar" => Op::InBar(count("a")?, count("b")?.max(1)),
        "on_grid" => Op::OnGrid(span("a")?),
        other => return Err(format!("no way to reckon {other}")),
    };
    ops.push(op);
    Ok(())
}

impl Value {
    pub fn at(&self, at: &At) -> f64 {
        let mut kept = [0f64; DEEP + 2];
        let mut n = 0;
        for op in &self.0 {
            let phase = |span: &Span| {
                let (start, long) = span.around(at.bars, at.place);
                ((at.place - start) / long).clamp(0.0, 1.0)
            };
            let truth = |is: bool| is as u8 as f64;
            let two = |f: fn(f64, f64) -> f64| f(kept[n - 2], kept[n - 1]);
            let (took, value) = match op {
                Op::Number(x) => (0, *x),
                Op::Knob(i) => (0, at.knobs.get(*i).copied().unwrap_or(0.0) as f64),
                Op::Velocity => (0, at.velocity),
                Op::Pitch => (0, at.pitch as f64),
                Op::Beat => (0, (at.place - at.bars.bar_at(at.place).1).max(0.0)),
                Op::Bar => (0, (at.bars.bar_at(at.place).0 + 1) as f64),
                Op::Plus => (2, two(|a, b| a + b)),
                Op::Minus => (2, two(|a, b| a - b)),
                Op::Times => (2, two(|a, b| a * b)),
                Op::Above => (2, two(|a, b| (a > b) as u8 as f64)),
                Op::Either => (2, two(f64::max)),
                Op::Not => (1, 1.0 - kept[n - 1]),
                Op::Draw(which) => (0, at.draw.of(*which).at(at.drawn).on(at.pitch).even()),
                Op::Phase(span) => (0, phase(span)),
                Op::Wave(shape, span) => {
                    let p = phase(span);
                    let up = match shape {
                        Wave::Sine => 0.5 - 0.5 * (p * std::f64::consts::TAU).cos(),
                        Wave::Triangle => 1.0 - (2.0 * p - 1.0).abs(),
                        Wave::Square => truth(p < 0.5),
                    };
                    (0, up)
                }
                Op::Sequence(values, step) => {
                    let k = (at.place / step.beats(at.bars, at.place) + 1e-6).floor() as i64;
                    (0, values.get(k.rem_euclid(values.len().max(1) as i64) as usize).copied().unwrap_or(0.0))
                }
                Op::InBar(which, of) => (0, truth(at.bars.bar_at(at.place).0.rem_euclid(*of) == which - 1)),
                Op::OnGrid(grid) => {
                    let (start, long) = grid.around(at.bars, at.place);
                    let into = at.place - start;
                    (0, truth(into < NEAR || long - into < NEAR))
                }
            };
            n -= took;
            kept[n] = value;
            n += 1;
        }
        kept[0]
    }

    pub fn is(&self, at: &At) -> bool {
        self.at(at) > 0.0
    }
}

/// A part a script's notes go through.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    /// What comes into the device.
    Input,
    Merge {
        of: Vec<usize>,
    },
    /// Something done to each note by itself.
    Each {
        of: usize,
        #[serde(flatten)]
        act: Act,
    },
    Arp {
        of: usize,
        order: String,
        rate: Span,
        octaves: Value,
        gate: Value,
        swing: Value,
        hold: bool,
    },
    Quantize {
        of: usize,
        grid: Span,
        amount: Value,
    },
    Echo {
        of: usize,
        every: Span,
        times: Value,
        fade: Value,
        transpose: f64,
    },
    Strum {
        of: usize,
        time: Value,
        down: bool,
    },
    Humanize {
        of: usize,
        timing: Value,
        velocity: Value,
        seed: f64,
    },
    Pattern(Pattern),
    Generate(Generate),
}

impl Node {
    /// The parts it takes its notes from.
    pub fn takes(&self) -> &[usize] {
        match self {
            Node::Input => &[],
            Node::Merge { of } => of,
            Node::Each { of, .. } | Node::Arp { of, .. } | Node::Quantize { of, .. } | Node::Echo { of, .. } | Node::Strum { of, .. } | Node::Humanize { of, .. } => std::slice::from_ref(of),
            // The keys held, which are the device's.
            Node::Pattern(p) if p.line.runs == Run::WhileHeld => &[0],
            Node::Generate(g) if g.line.runs == Run::WhileHeld => &[0],
            Node::Pattern(_) | Node::Generate(_) => &[],
        }
    }
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "act", content = "by", rename_all = "snake_case")]
pub enum Act {
    Where(Value),
    Transpose(i32),
    ScaleSteps(i32),
    Snap,
    /// Written in C in a scale of these notes, to be played in the song's.
    InSongKey(Vec<u8>),
    Harmonize(Vec<i32>),
    Velocity(Value),
    Length(Span),
    Delay(Span),
    Rhythm(Rhythm),
}

/// What each step of a rhythm does.
#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Rhythm {
    pub steps: Beats,
    pub step: Span,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Beats(Vec<u8>);

impl Beats {
    /// How much louder a note on step `k` is than it would be, or None where it has none.
    pub fn on(&self, k: i64) -> Option<f64> {
        match self.0.get(k.rem_euclid(self.0.len().max(1) as i64) as usize) {
            Some(1) => Some(1.0),
            Some(2) => Some(1.3),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
pub enum Run {
    WithSong,
    WhileHeld,
    Always,
}

/// What a pattern and a generator have in common: steps through time, and how their notes are.
#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Line {
    pub runs: Run,
    pub step: Span,
    pub root: Option<u8>,
    pub velocity: Option<Value>,
    pub gate: Value,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Pattern {
    #[serde(flatten)]
    pub line: Line,
    pub steps: Vec<Step>,
}

#[derive(Clone, PartialEq, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Step {
    pub keys: Vec<u8>,
    pub hold: bool,
    pub velocity: Option<Value>,
    pub chance: Option<Value>,
    pub length: Option<Span>,
    pub slide: bool,
    pub strikes: u32,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Generate {
    #[serde(flatten)]
    pub line: Line,
    pub notes: Keys,
    pick: Pick,
    furthest: i32,
    pub chance: Option<Value>,
    pub rhythm: Option<Beats>,
    pub seed: f64,
    pub repeats: Option<Span>,
    /// Which of its notes each step takes, worked out beforehand (`Plan::read`).
    #[serde(skip)]
    pub picks: Vec<u16>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
enum Pick {
    Random,
    Up,
    Down,
    UpDown,
    Walk,
}

/// The notes a generator takes.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(untagged)]
pub enum Keys {
    List { keys: Vec<u8> },
    /// The song's scale from a note on, over so many octaves; the white keys where it has none.
    Song { song: u8, octaves: i32 },
}

impl Keys {
    fn count(&self) -> usize {
        match self {
            Keys::List { keys } => keys.len().max(1),
            Keys::Song { octaves, .. } => *octaves as usize * 7 + 1,
        }
    }

    /// The `pick`th of them, where the song's scale is `mask`.
    pub fn key(&self, pick: usize, mask: u16) -> Option<u8> {
        match self {
            Keys::List { keys } => keys.get(pick).copied(),
            Keys::Song { song, octaves } => {
                let mask = if mask == 0 { WHITE_KEYS } else { mask };
                let first = crate::audio::note_fx::snap_to_scale(*song, mask, 1)? as i32;
                // A scale has as many notes as it has: past the octaves asked for they start over.
                let size = mask.count_ones() as i32;
                let steps = pick as i32 % (octaves * size + 1);
                u8::try_from(scale::stepped(first, steps, mask)).ok().filter(|p| *p < 128)
            }
        }
    }
}

impl Generate {
    fn picks(&self) -> Vec<u16> {
        let (count, draw) = (self.notes.count() as i64, Draw::new(self.seed as u32));
        let mut at = draw.of(1).even() * count as f64;
        (0..PICKS as i64)
            .map(|k| {
                let one = draw.of(2).at(k as f64).even();
                let turn = (2 * count - 2).max(1);
                let pick = match self.pick {
                    Pick::Random => (one * count as f64) as i64,
                    Pick::Up => k % count,
                    Pick::Down => count - 1 - k % count,
                    Pick::UpDown => (count - 1) - (count - 1 - k % turn).abs(),
                    Pick::Walk => {
                        // On to one that isn't the same, back in from the ends.
                        let far = (one * 2.0 * self.furthest as f64).floor() as i64 - self.furthest as i64;
                        let to = at as i64 + if far >= 0 { far + 1 } else { far };
                        let to = if to < 0 { -to } else if to >= count { 2 * count - 2 - to } else { to };
                        at = to.clamp(0, count - 1) as f64;
                        at as i64
                    }
                };
                pick.clamp(0, count - 1) as u16
            })
            .collect()
    }

    /// Which note step `k` takes.
    pub fn pick(&self, k: i64) -> usize {
        self.picks[k.rem_euclid(PICKS as i64) as usize] as usize
    }
}

/// The index of an arpeggio's order among `arp::PATTERNS`.
pub fn order(name: &str) -> usize {
    match name {
        "Down" => arp::DOWN,
        "UpDown" => arp::UP_DOWN,
        "DownUp" => arp::DOWN_UP,
        "Converge" => arp::CONVERGE,
        "Diverge" => arp::DIVERGE,
        "AsPlayed" => arp::AS_PLAYED,
        "Random" => arp::RANDOM,
        "Shuffle" => arp::SHUFFLE,
        "Chord" => arp::CHORD,
        _ => arp::UP,
    }
}

impl Plan {
    /// Lets notes through as they are.
    pub fn nothing() -> Self {
        Self { knobs: Vec::new(), nodes: vec![Node::Input], plays: 0 }
    }

    /// What `text`, which the prelude wrote, says.
    pub fn read(text: &str) -> Result<Self, String> {
        let mut plan: Plan = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let count = plan.nodes.len();
        let in_order = plan.nodes.iter().enumerate().all(|(i, n)| n.takes().iter().all(|from| *from < i));
        let merged: usize = plan.nodes.iter().map(|n| if let Node::Merge { of } = n { of.len() } else { 0 }).sum();
        if merged > MOST_PARTS {
            return Err(format!("There is more to merge than the device plays: {MOST_PARTS} at the most"));
        }
        if count > MOST_PARTS || plan.plays >= count || !in_order || plan.nodes[0] != Node::Input {
            return Err("its parts don't fit together".into());
        }
        for node in &mut plan.nodes {
            if let Node::Generate(g) = node {
                g.picks = g.picks();
            }
        }
        Ok(plan)
    }
}
