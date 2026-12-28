//! What an Audio Script says, as the device plays it: the knobs it has and the parts the sound goes
//! through, each after those it takes its sound from. Read from what `sound.luau` writes. What one note
//! of an Instrument Script goes through, and what is done to all of them after, are two more of these
//! (`instrument`).
//!
//! **How late everything is** is worked out here, and nowhere said by the script. Each part has a
//! stamp: how many samples after the song's own time its sound comes. What comes into the device has 0;
//! a part's is that of the latest sound it takes and what it takes itself (`Node::latency`, which for one
//! of mms's own effects is what that device tells the mixer). A part with several sounds has the earlier
//! ones held back until the latest is there, so what is put together is always in step, and the stamp
//! of what the script returns is what the device tells the mixer.
//!
//! Round a loop the time it takes on the way is taken off the time it is asked to take, so echoes fall
//! where they are said to whatever is done to them (`Plan::stamps`).

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value as Json;

use super::value::{Knob, Span, Value, Wave};
use crate::audio::echo_line::NEAREST;
use crate::model::{Device, Uid, filter};

/// The most parts a script has, how many of them are effects of mms's own, how many of those are
/// reverbs, and how many keep a stretch of sound to give it back later.
pub const MOST_PARTS: usize = 64;
const MOST_EFFECTS: usize = 16;
const MOST_REVERBS: usize = 4;
const MOST_LINES: usize = 12;
/// The longest a length of time is that a sound is heard later by, and one in milliseconds that moves,
/// in seconds.
pub const LONGEST: f64 = 16.0;
pub const LONGEST_MOVING: f64 = 2.0;

#[derive(Clone, PartialEq, Debug)]
pub struct Plan {
    pub knobs: Vec<Knob>,
    pub nodes: Vec<Node>,
    pub ears: Vec<Ear>,
    /// How fast each wave that has a speed of its own turns, in Hz.
    pub turns: Vec<Value>,
    /// The part whose sound comes out.
    pub plays: usize,
    /// For each part, whether anything of it is heard, and what moves it.
    pub used: Vec<bool>,
    pub moved: Vec<Moved>,
}

/// A sound followed: how loud it is, and how fast that is taken to rise and fall, in milliseconds.
#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Ear {
    pub of: usize,
    pub attack: f64,
    pub release: f64,
}

/// What the numbers of a part go by beside the song and the knobs, those of what turns too: which of
/// `Plan::ears` and `Plan::turns`, in order.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Moved {
    pub ears: Vec<usize>,
    pub turns: Vec<usize>,
}

/// How much later something is heard.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Time {
    Span(Span),
    Milliseconds(Value),
}

impl Time {
    /// The most seconds it is.
    pub fn room(&self) -> f64 {
        match self {
            Time::Span(_) => LONGEST,
            Time::Milliseconds(ms) => ms.still().map_or(LONGEST_MOVING, |ms| (ms / 1000.0).clamp(0.0, LONGEST)),
        }
    }

    fn values(&self) -> Option<&Value> {
        if let Time::Milliseconds(ms) = self { Some(ms) } else { None }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Mid,
    Side,
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lift {
    Bell,
    Low,
    High,
}

/// A part of the sound's way.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    /// What comes into the device, and the sound picked in its Sidechain.
    Input,
    Sidechain,
    Tone { pitch: Value, shape: Wave },
    Noise,
    Gain { of: usize, by: Value, decibels: bool },
    Blend { of: usize, with: usize, amount: Value },
    Ring { of: usize, with: usize },
    Pan { of: usize, to: Value },
    Width { of: usize, to: Value },
    Side { of: usize, which: Side },
    Filter { of: usize, #[serde(deserialize_with = "filter_kind")] filter: usize, cutoff: Value, resonance: Value },
    Lift { of: usize, shape: Lift, at: Value, gain: Value, q: Value },
    /// What is below; what is above is what `Above` has of it.
    Split { of: usize, at: Value },
    Above { of: usize },
    Delay { of: usize, time: Time },
    /// What comes round a loop: what went into its `Feedback`, a time ago.
    Round { time: Time },
    Feedback { of: usize, round: usize, through: usize, amount: Value },
    /// One of mms's own effects.
    Effect(Box<Effect>),
    Mix { of: Vec<usize> },
    Stereo { left: usize, right: usize },
    /// What only a note is made of: waves, `fm` moving one `depth` far (in radians), things struck and
    /// strings, set going by `driven` in place of a pluck.
    Osc {
        shape: Shape,
        table: usize,
        pitch: Value,
        unison: usize,
        detune: Value,
        spread: Value,
        fm: Option<usize>,
        depth: Value,
        feedback: Value,
        start: f64,
        /// How wide a square is, and where in its row a wavetable.
        moved: Value,
    },
    Struck { shape: usize, pitch: Value, decay: Value, damping: Value, position: Value, hardness: Value, bend: Value },
    Pluck { pitch: Value, decay: Value, damping: Value, stiffness: Value, position: Value, hardness: Value, driven: Option<usize> },
    /// What `read` says of a sample, from `from` of the way into it, as recorded or at `pitch`, `root`
    /// the key it was recorded at; and grains of it.
    Sample { read: usize, pitch: Option<Value>, root: Option<Value>, speed: Value, from: Value },
    Grains { read: usize, pitch: Option<Value>, root: Option<Value>, speed: Value, position: Value, size: Value, density: Value, spray: Value, jitter: Value, unison: usize, detune: Value },
    /// As loud as the note's envelope is, and as `by` has it.
    Amp { of: usize, envelope: usize, by: Value },
    Drive { of: usize, amount: Value },
    Fold { of: usize, amount: Value },
}

/// The shape of a note's wave.
#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Sine,
    Triangle,
    Saw,
    Square,
    Table,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(try_from = "Written")]
pub struct Effect {
    pub of: usize,
    pub key: Option<usize>,
    /// The device, its parameters as they are where nothing moves them.
    pub device: Device,
    /// The parameters that are set to something, each to a value and that many times it.
    pub sets: Vec<(usize, Value, f64)>,
}

/// An effect as it is written.
#[derive(Deserialize)]
struct Written {
    of: usize,
    key: Option<usize>,
    device: String,
    fixed: Vec<Fixed>,
    sets: Vec<Set>,
}

#[derive(Deserialize)]
struct Fixed {
    param: String,
    to: Json,
}

#[derive(Deserialize)]
struct Set {
    param: String,
    by: Value,
    times: f64,
}

impl TryFrom<Written> for Effect {
    type Error = String;

    fn try_from(w: Written) -> Result<Self, String> {
        let mut device = Device::create(&w.device, Uid(0)).ok_or_else(|| format!("there is no {}", w.device))?;
        let find = |device: &Device, name: &str| device.params.iter().position(|p| p.name == name).ok_or_else(|| format!("{} has no {name}", w.device));
        for f in &w.fixed {
            let at = find(&device, &f.param)?;
            let to = f.to.as_str().map_or_else(|| f.to.to_string(), str::to_string);
            device.params[at].value = device.params[at].read(&to).ok_or_else(|| format!("{} of {} is never {to}", f.param, w.device))?;
        }
        let mut sets = Vec::new();
        for s in w.sets {
            let at = find(&device, &s.param)?;
            if device.latency_params().contains(&at) {
                return Err(format!("{} of {} can't move: it is how late it is", s.param, w.device));
            }
            sets.push((at, s.by, s.times));
        }
        Ok(Self { of: w.of, key: w.key, device, sets })
    }
}

fn filter_kind<'de, D: serde::Deserializer<'de>>(from: D) -> Result<usize, D::Error> {
    let name = String::deserialize(from)?;
    filter::KINDS.iter().position(|k| *k == name).ok_or_else(|| serde::de::Error::custom(format!("there is no {name} filter")))
}

impl Node {
    /// The parts whose sounds it takes, all brought in step.
    pub fn takes(&self) -> Vec<usize> {
        match self {
            Node::Input | Node::Sidechain | Node::Tone { .. } | Node::Noise | Node::Round { .. } | Node::Struck { .. } | Node::Sample { .. } | Node::Grains { .. } => Vec::new(),
            Node::Osc { fm: by, .. } | Node::Pluck { driven: by, .. } => by.iter().copied().collect(),
            Node::Gain { of, .. } | Node::Pan { of, .. } | Node::Width { of, .. } | Node::Side { of, .. } | Node::Filter { of, .. } | Node::Lift { of, .. } | Node::Split { of, .. } | Node::Above { of } | Node::Delay { of, .. } | Node::Amp { of, .. } | Node::Drive { of, .. } | Node::Fold { of, .. } => vec![*of],
            Node::Blend { of, with, .. } | Node::Ring { of, with } => vec![*of, *with],
            Node::Feedback { of, through, .. } => vec![*of, *through],
            Node::Effect(e) => std::iter::once(e.of).chain(e.key).collect(),
            Node::Mix { of } => of.clone(),
            Node::Stereo { left, right } => vec![*left, *right],
        }
    }

    /// The numbers it goes by.
    pub(super) fn values(&self) -> Vec<&Value> {
        match self {
            Node::Tone { pitch: v, .. } | Node::Gain { by: v, .. } | Node::Blend { amount: v, .. } | Node::Pan { to: v, .. } | Node::Width { to: v, .. } | Node::Split { at: v, .. } | Node::Feedback { amount: v, .. } => vec![v],
            Node::Filter { cutoff, resonance, .. } => vec![cutoff, resonance],
            Node::Lift { at, gain, q, .. } => vec![at, gain, q],
            Node::Delay { time, .. } | Node::Round { time } => time.values().into_iter().collect(),
            Node::Effect(e) => e.sets.iter().map(|(_, v, _)| v).collect(),
            Node::Osc { pitch, detune, spread, depth, feedback, moved, .. } => vec![pitch, detune, spread, depth, feedback, moved],
            Node::Struck { pitch, decay, damping, position, hardness, bend, .. } => vec![pitch, decay, damping, position, hardness, bend],
            Node::Pluck { pitch, decay, damping, stiffness, position, hardness, .. } => vec![pitch, decay, damping, stiffness, position, hardness],
            Node::Sample { pitch, root, speed, from, .. } => pitch.iter().chain(root).chain([speed, from]).collect(),
            Node::Grains { pitch, root, speed, position, size, density, spray, jitter, detune, .. } => pitch.iter().chain(root).chain([speed, position, size, density, spray, jitter, detune]).collect(),
            Node::Amp { by: v, .. } | Node::Drive { amount: v, .. } | Node::Fold { amount: v, .. } => vec![v],
            Node::Input | Node::Sidechain | Node::Noise | Node::Ring { .. } | Node::Side { .. } | Node::Above { .. } | Node::Mix { .. } | Node::Stereo { .. } => Vec::new(),
        }
    }

    /// How many samples it takes to give what it was given, at the rate `rate`.
    fn latency(&self, rate: f32) -> i64 {
        match self {
            Node::Effect(e) => e.device.builtin_latency(rate) as i64,
            // Sooner than this a line can't be read. Where it may be asked to be, it is that late, and
            // that much less later.
            Node::Delay { time, .. } if time.values().is_some_and(|ms| ms.still().is_none_or(|ms| ms / 1000.0 * rate as f64 <= NEAREST)) => NEAREST as i64,
            _ => 0,
        }
    }

    /// Whether `next` goes on from where this is: the same thing done to the same sounds, by however
    /// other numbers.
    fn same(&self, next: &Node) -> bool {
        self.takes() == next.takes()
            && match (self, next) {
                (Node::Filter { filter: a, .. }, Node::Filter { filter: b, .. }) => a == b,
                (Node::Delay { time: a, .. }, Node::Delay { time: b, .. }) | (Node::Round { time: a }, Node::Round { time: b }) => a.room() == b.room(),
                (Node::Feedback { round: a, .. }, Node::Feedback { round: b, .. }) => a == b,
                (Node::Osc { shape: a, table: at, unison: au, start: r, .. }, Node::Osc { shape: b, table: bt, unison: bu, start: s, .. }) => (a, at, au, r) == (b, bt, bu, s),
                (Node::Sample { read: a, .. }, Node::Sample { read: b, .. }) => a == b,
                (Node::Grains { read: a, unison: au, .. }, Node::Grains { read: b, unison: bu, .. }) => (a, au) == (b, bu),
                (Node::Amp { envelope: a, .. }, Node::Amp { envelope: b, .. }) => a == b,
                (Node::Effect(a), Node::Effect(b)) => {
                    let fixed = |e: &Effect| e.device.params.iter().map(|p| p.value).collect::<Vec<_>>();
                    a.device.name == b.device.name && a.key == b.key && fixed(a) == fixed(b)
                }
                (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
            }
    }
}

/// How late each part is: when it has all it takes, and when it gives what it makes of that, in
/// samples after the song's own time. Round a loop that may be before it: what comes round is made
/// ready early for what is done to it on the way.
#[derive(Clone, PartialEq, Debug)]
pub struct Stamps {
    pub takes: Vec<i64>,
    pub gives: Vec<i64>,
    /// How late what the script returns is.
    pub total: u32,
}

/// A stamp before the loops it is in are closed: the latest of these, each so many samples after
/// what comes round a loop (its `Round`), or after the song's own time.
type Late = Vec<(Option<usize>, i64)>;

fn latest(all: impl IntoIterator<Item = (Option<usize>, i64)>) -> Late {
    let mut out = Late::new();
    for (from, late) in all {
        match out.iter_mut().find(|o| o.0 == from) {
            Some(o) => o.1 = o.1.max(late),
            None => out.push((from, late)),
        }
    }
    out
}

/// What `late` is with the loops closed so far put in for what comes round them.
fn closed(late: &Late, loops: &HashMap<usize, Late>) -> Late {
    let mut late = late.clone();
    while let Some(at) = late.iter().position(|(from, _)| from.is_some_and(|r| loops.contains_key(&r))) {
        let (from, after) = late.swap_remove(at);
        let round = &loops[&from.expect("found by it")];
        late = latest(late.into_iter().chain(round.iter().map(|(from, l)| (*from, l + after))));
    }
    late
}

impl Plan {
    pub fn read(text: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Raw {
            knobs: Vec<Knob>,
            nodes: Vec<Node>,
            ears: Vec<Ear>,
            turns: Vec<Value>,
            plays: usize,
        }
        let Raw { knobs, nodes, ears, turns, plays } = serde_json::from_str(text).map_err(|e| e.to_string())?;
        Self::new(knobs, nodes, ears, turns, plays)
    }

    /// The one that gives what the part `plays` does.
    pub fn new(knobs: Vec<Knob>, nodes: Vec<Node>, ears: Vec<Ear>, turns: Vec<Value>, plays: usize) -> Result<Self, String> {
        let count = nodes.len();
        let known = |i: &usize| *i < count;
        let in_order = nodes.iter().enumerate().all(|(i, n)| n.takes().iter().all(|from| *from < i)) && known(&plays) && ears.iter().all(|e| known(&e.of));
        if !in_order {
            return Err("its parts don't fit together".into());
        }
        let moved: Vec<Moved> = nodes.iter().map(|n| moved(n, &turns)).collect();
        let used = used(&nodes, &ears, &moved, plays);
        let plan = Self { knobs, nodes, ears, turns, plays, used, moved };
        let most = |what: &str, most: usize, is: &dyn Fn(&Node) -> bool| {
            let there = plan.parts().filter(|(_, n)| is(n)).count();
            if there > most { Err(format!("There is more to play than a device does: {there} {what}, {most} at the most")) } else { Ok(()) }
        };
        most("parts", MOST_PARTS, &|_| true)?;
        most("effects", MOST_EFFECTS, &|n| matches!(n, Node::Effect(_)))?;
        most("reverbs", MOST_REVERBS, &|n| matches!(n, Node::Effect(e) if e.device.name == "Reverb"))?;
        most("delays and feedbacks", MOST_LINES, &|n| matches!(n, Node::Delay { .. } | Node::Round { .. }))?;
        // Each is held back on a line of its own.
        let together: usize = plan.parts().map(|(_, n)| if let Node::Mix { of } = n { of.len() } else { 0 }).sum();
        if together > MOST_PARTS {
            return Err(format!("There is more to put together than a device does: {MOST_PARTS} sounds at the most"));
        }
        Ok(plan)
    }

    /// The parts that are heard, each with its place.
    pub fn parts(&self) -> impl Iterator<Item = (usize, &Node)> {
        self.nodes.iter().enumerate().filter(|(i, _)| self.used[*i])
    }

    /// How late the device is at the rate `rate`, in samples.
    pub fn latency(&self, rate: f32) -> u32 {
        self.stamps(rate).total
    }

    /// How late each part is at the rate `rate`.
    ///
    /// A loop's sound is written down when the later of what goes into it and what came round it is
    /// there, at W, and read a time ago. On the way round it takes K. So that nothing waits for it, what
    /// comes round is read K before W: the line itself is then as much shorter than the time asked for
    /// as the way round is long, and the whole of it takes that time.
    pub fn stamps(&self, rate: f32) -> Stamps {
        let mut loops: HashMap<usize, Late> = HashMap::new();
        let mut takes: Vec<Late> = vec![Late::new(); self.nodes.len()];
        let mut gives = takes.clone();
        for (i, node) in self.parts() {
            let heard = |of: usize| self.moved[of].ears.iter().map(|e| self.ears[*e].of);
            let all = |from: Vec<usize>| latest(std::iter::once((None, i64::MIN / 4)).chain(from.into_iter().flat_map(|f| closed(&gives[f], &loops))));
            match node {
                Node::Round { .. } => (takes[i], gives[i]) = (vec![(Some(i), 0)], vec![(Some(i), 0)]),
                Node::Feedback { of, round, through, .. } => {
                    let back = closed(&gives[*through], &loops);
                    let way = back.iter().find(|(from, _)| *from == Some(*round)).map_or(0, |(_, late)| *late);
                    let written = latest(all(std::iter::once(*of).chain(heard(i)).chain(heard(*round)).collect()).into_iter().chain(back.into_iter().filter(|(from, _)| *from != Some(*round))));
                    // What moves it may itself follow what comes round, and then is as late.
                    let written: Late = written.into_iter().filter(|(from, _)| *from != Some(*round)).collect();
                    loops.insert(*round, written.iter().map(|(from, late)| (*from, late - way)).collect());
                    (takes[i], gives[i]) = (written.clone(), written);
                }
                _ => {
                    let sounds = node.takes();
                    let own = sounds.is_empty().then_some((None, 0));
                    takes[i] = latest(own.into_iter().chain(all(sounds.into_iter().chain(heard(i)).collect())));
                    gives[i] = takes[i].iter().map(|(from, late)| (*from, late + node.latency(rate))).collect();
                }
            }
        }
        let number = |late: &Late| closed(late, &loops).into_iter().map(|(_, late)| late).max().unwrap_or(0);
        let gives: Vec<i64> = gives.iter().map(number).collect();
        let total = gives[self.plays].max(0) as u32;
        Stamps { takes: takes.iter().map(number).collect(), gives, total }
    }

    /// Whether `next` is this with other numbers, so what plays this goes on with it.
    pub fn same(&self, next: &Plan) -> bool {
        let ears = |p: &Plan| p.ears.iter().map(|e| e.of).collect::<Vec<_>>();
        self.plays == next.plays && self.used == next.used && self.moved == next.moved && ears(self) == ears(next) && self.nodes.len() == next.nodes.len() && self.nodes.iter().zip(&next.nodes).all(|(a, b)| a.same(b))
    }
}

/// What moves `node`: what its numbers go by, and what the speeds of those that turn do.
fn moved(node: &Node, turns: &[Value]) -> Moved {
    let mut moved = Moved::default();
    let mut values = node.values();
    while let Some(value) = values.pop() {
        moved.ears.extend(value.heard());
        for turn in value.turning().filter(|t| *t < turns.len()) {
            if !moved.turns.contains(&turn) {
                moved.turns.push(turn);
                values.push(&turns[turn]);
            }
        }
    }
    moved.ears.sort_unstable();
    moved.ears.dedup();
    moved.turns.sort_unstable();
    moved
}

/// Which of `nodes` have a part in what `plays` gives.
fn used(nodes: &[Node], ears: &[Ear], moved: &[Moved], plays: usize) -> Vec<bool> {
    let mut used = vec![false; nodes.len()];
    let mut next = vec![plays];
    while let Some(i) = next.pop() {
        if std::mem::replace(&mut used[i], true) {
            continue;
        }
        next.extend(nodes[i].takes());
        next.extend(moved[i].ears.iter().map(|e| ears[*e].of));
        match &nodes[i] {
            Node::Feedback { round, .. } => next.push(*round),
            // What comes round is what its feedback writes, wherever it is heard.
            Node::Round { .. } => next.extend(nodes.iter().position(|n| matches!(n, Node::Feedback { round, .. } if *round == i))),
            _ => {}
        }
    }
    used
}
